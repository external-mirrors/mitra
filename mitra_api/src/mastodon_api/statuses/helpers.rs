use std::collections::HashSet;

use actix_web::{http::Uri, HttpResponse};
use uuid::Uuid;

use mitra_activitypub::authority::Authority;
use mitra_config::Instance;
use mitra_models::{
    accounts::types::UserAccountDetailed,
    database::{DatabaseClient, DatabaseError},
    emojis::types::{CustomEmoji as DbCustomEmoji},
    posts::{
        queries::get_post_by_id,
        helpers::{add_related_posts, add_user_actions, can_link_post},
        types::{
            ContentType,
            PostDetailed as DbPostDetailed,
            Visibility,
        },
    },
    relationships::queries::get_subscribers,
};
use mitra_utils::{
    html::clean_html_all,
    markdown::markdown_lite_to_html,
};
use mitra_validators::{
    errors::ValidationError,
    polls::clean_poll_option_name,
    posts::clean_local_content,
};

use crate::mastodon_api::{
    errors::MastodonError,
    media_server::ClientMediaServer,
    microsyntax::{
        emojis::{find_emojis, replace_emoji_shortcodes},
        hashtags::{find_hashtags, replace_hashtags},
        links::{find_linked_posts, insert_quote, replace_object_links},
        mentions::{find_mentioned_profiles, replace_mentions},
    },
    pagination::{
        get_last_item,
        get_paginated_response,
        PageSize,
    },
};

use super::types::{
    Status,
    POST_CONTENT_TYPE_HTML,
    POST_CONTENT_TYPE_MARKDOWN,
    POST_CONTENT_TYPE_TEXT,
};

pub struct PostContent {
    pub content: String,
    pub content_source: Option<String>,
    pub content_source_type: Option<ContentType>,
    pub mentions: Vec<Uuid>,
    pub hashtags: Vec<String>,
    pub links: Vec<Uuid>,
    pub linked: Vec<DbPostDetailed>,
    pub emojis: Vec<DbCustomEmoji>,
}

async fn parse_microsyntaxes(
    db_client: &impl DatabaseClient,
    instance: &Instance,
    mut content: String,
) -> Result<PostContent, DatabaseError> {
    let authority = Authority::from(instance);
    // Mentions
    let mention_map = find_mentioned_profiles(
        db_client,
        &instance.webfinger_hostname(),
        &content,
    ).await?;
    content = replace_mentions(
        &mention_map,
        &instance.webfinger_hostname(),
        &authority,
        &content,
    );
    let mentions = mention_map.values().map(|profile| profile.id).collect();
    // Hashtags
    let hashtags = find_hashtags(&content);
    content = replace_hashtags(
        instance.uri_str(),
        &content,
        &hashtags,
    );
    // Links
    let link_map = find_linked_posts(
        db_client,
        &authority,
        &content,
    ).await?;
    content = replace_object_links(
        &link_map,
        &content,
    );
    let links = link_map.values().map(|post| post.id).collect();
    let linked = link_map.into_values().collect();
    // Emojis
    let custom_emoji_map = find_emojis(
        db_client,
        &content,
    ).await?;
    content = replace_emoji_shortcodes(&content, &custom_emoji_map);
    let emojis = custom_emoji_map.into_values().collect();
    Ok(PostContent {
        content,
        content_source: None,
        content_source_type: None,
        mentions,
        hashtags,
        links,
        linked,
        emojis,
    })
}

pub async fn parse_content(
    db_client: &impl DatabaseClient,
    instance: &Instance,
    content: &str,
    content_type: &str,
    maybe_quote_of_id: Option<Uuid>,
) -> Result<PostContent, MastodonError> {
    let (
        content_html,
        content_source,
        content_source_type,
    ) = match content_type {
        POST_CONTENT_TYPE_TEXT => (
            clean_html_all(content),
            content.to_owned(),
            ContentType::Text,
        ),
        POST_CONTENT_TYPE_HTML => (
            content.to_owned(),
            content.to_owned(),
            ContentType::Html,
        ),
        POST_CONTENT_TYPE_MARKDOWN => {
            let content_html = markdown_lite_to_html(content)
                .map_err(|_| ValidationError("invalid markdown"))?;
            (
                content_html,
                content.to_owned(),
                ContentType::Markdown,
            )
        },
        _ => return Err(ValidationError("unsupported post format").into()),
    };
    let mut output = parse_microsyntaxes(
        db_client,
        instance,
        content_html,
    ).await?;
    output.content_source = Some(content_source);
    output.content_source_type = Some(content_source_type);
    if let Some(quote_of_id) = maybe_quote_of_id {
        let quote_of = match get_post_by_id(db_client, quote_of_id).await {
            Ok(post) if can_link_post(&post) => post,
            Ok(_) | Err(DatabaseError::NotFound(_)) => {
                return Err(ValidationError("quoted post does not exist").into());
            },
            Err(other_error) => return Err(other_error.into()),
        };
        if !output.links.contains(&quote_of.id) {
            let authority = Authority::from(instance);
            output.content = insert_quote(
                &authority,
                &output.content,
                &quote_of,
            );
            output.links.insert(0, quote_of.id);
            output.linked.insert(0, quote_of);
        };
    };
    output.content = clean_local_content(&output.content);
    Ok(output)
}

pub async fn parse_poll_options(
    db_client: &impl DatabaseClient,
    poll_options: &[String],
) -> Result<(Vec<String>, Vec<DbCustomEmoji>), DatabaseError> {
    let custom_emoji_map =
        find_emojis(db_client, &poll_options.join(" ")).await?;
    let results = poll_options.iter()
        .map(|name| {
            let name = replace_emoji_shortcodes(name, &custom_emoji_map);
            let name = clean_poll_option_name(&name);
            name
        })
        .collect();
    let emojis = custom_emoji_map.into_values().collect();
    Ok((results, emojis))
}

pub async fn prepare_mentions(
    db_client: &impl DatabaseClient,
    author_id: Uuid,
    visibility: Visibility,
    maybe_in_reply_to: Option<&DbPostDetailed>,
    mut mentions: Vec<Uuid>,
) -> Result<Vec<Uuid>, DatabaseError> {
    // Extend mentions
    if let Some(in_reply_to) = maybe_in_reply_to {
        // TODO: can be removed in the future. This is only useful
        // for legacy records where association
        // with a group doesn't exist.
        if let Some(group) = in_reply_to.mentions
            .iter()
            .find(|profile| profile.is_group())
        {
            mentions.insert(0, group.id);
        };
        if in_reply_to.author.id != author_id {
            // Mention the author of the parent post
            mentions.insert(0, in_reply_to.author.id);
        };
    };
    if visibility == Visibility::Subscribers {
        // Mention all subscribers.
        // This makes post accessible only to active subscribers
        // and is required for sending activities to subscribers
        // on other instances.
        let subscribers = get_subscribers(db_client, author_id).await?
            .into_iter().map(|profile| profile.id);
        mentions.extend(subscribers);
    };
    // Remove duplicate mentions (order is preserved)
    let mut mention_set = HashSet::new();
    mentions.retain(|mention| mention_set.insert(*mention));
    Ok(mentions)
}

/// Load related objects and build status for API response
pub async fn build_status(
    db_client: &impl DatabaseClient,
    authority: &Authority,
    media_server: &ClientMediaServer,
    user: Option<&UserAccountDetailed>,
    mut post: DbPostDetailed,
) -> Result<Status, DatabaseError> {
    add_related_posts(db_client, vec![&mut post]).await?;
    if let Some(user) = user {
        add_user_actions(db_client, user.id, vec![&mut post]).await?;
    };
    let status = Status::from_post(authority, media_server, post);
    Ok(status)
}

pub async fn build_status_list(
    db_client: &impl DatabaseClient,
    authority: &Authority,
    media_server: &ClientMediaServer,
    user: Option<&UserAccountDetailed>,
    mut posts: Vec<DbPostDetailed>,
) -> Result<Vec<Status>, DatabaseError> {
    add_related_posts(db_client, posts.iter_mut().collect()).await?;
    if let Some(user) = user {
        add_user_actions(db_client, user.id, posts.iter_mut().collect()).await?;
    };
    let statuses: Vec<Status> = posts
        .into_iter()
        .map(|post| Status::from_post(authority, media_server, post))
        .collect();
    Ok(statuses)
}

#[expect(clippy::too_many_arguments)]
pub async fn get_paginated_status_list(
    db_client: &impl DatabaseClient,
    base_url: &str,
    authority: &Authority,
    media_server: &ClientMediaServer,
    request_uri: &Uri,
    maybe_current_user: Option<&UserAccountDetailed>,
    posts: Vec<DbPostDetailed>,
    limit: &PageSize,
) -> Result<HttpResponse, DatabaseError> {
    let maybe_last_id = get_last_item(&posts, limit).map(|post| post.id);
    let statuses = build_status_list(
        db_client,
        authority,
        media_server,
        maybe_current_user,
        posts,
    ).await?;
    let response = get_paginated_response(
        base_url,
        request_uri,
        statuses,
        maybe_last_id,
    );
    Ok(response)
}

#[cfg(test)]
mod tests {
    use serial_test::serial;
    use mitra_models::{
        database::test_utils::create_test_database,
        posts::test_utils::create_test_remote_post,
        profiles::test_utils::create_test_remote_profile,
    };
    use super::*;

    #[tokio::test]
    #[serial]
    async fn test_parse_content_empty_post() {
        let db_client = &create_test_database().await;
        let instance = Instance::for_test("https://local.example");
        let content = parse_content(
            db_client,
            &instance,
            "", // empty
            POST_CONTENT_TYPE_MARKDOWN,
            None,
        ).await.unwrap();
        assert_eq!(content.content, "");
        assert_eq!(content.content_source.unwrap(), "");
    }

    #[tokio::test]
    #[serial]
    async fn test_parse_content_object_link_and_mention() {
        let db_client = &mut create_test_database().await;
        let profile = create_test_remote_profile(
            db_client,
            "test",
            "social.example",
            "https://social.example/users/1",
        ).await;
        let _post = create_test_remote_post(
            db_client,
            profile.id,
            "test",
            "https://social.example/posts/1",
        ).await;
        let instance = Instance::for_test("https://local.example");
        let source = "@test@social.example test [[https://social.example/posts/1]].";
        let content = parse_content(
            db_client,
            &instance,
            source,
            POST_CONTENT_TYPE_MARKDOWN,
            None,
        ).await.unwrap();
        assert_eq!(
            content.content,
            r#"<p><span class="h-card"><a class="u-url mention" href="https://social.example/users/1" rel="noopener">@test</a></span> test <a href="https://social.example/posts/1" rel="noopener">https://social.example/posts/1</a>.</p>"#,
        );
        assert_eq!(content.mentions.len(), 1);
        assert_eq!(content.links.len(), 1);
    }

    #[tokio::test]
    #[serial]
    async fn test_parse_content_plaintext() {
        let db_client = &create_test_database().await;
        let instance = Instance::for_test("https://social.example");
        let source = "<b>this</b> **is** not #markdown";
        let content = parse_content(
            db_client,
            &instance,
            source,
            POST_CONTENT_TYPE_TEXT,
            None,
        ).await.unwrap();
        assert_eq!(content.content, r#"this **is** not <a class="hashtag" href="https://social.example/collections/tags/markdown" rel="tag noopener">#markdown</a>"#);
        assert_eq!(content.content_source.unwrap(), source);
    }
}
