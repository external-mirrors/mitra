use chrono::{DateTime, Utc};
use postgres_protocol::types::{text_from_sql, text_to_sql};
use postgres_types::{
    accepts,
    private::BytesMut,
    to_sql_checked,
    FromSql,
    IsNull,
    ToSql,
    Type,
};
use serde::Deserialize;
use tokio_postgres::Row;
use uuid::Uuid;

use mitra_utils::languages::Language;

use crate::{
    attachments::types::MediaAttachment,
    conversations::types::{
        Conversation,
        TrackingStatus,
    },
    database::{
        int_enum::{int_enum_from_sql, int_enum_to_sql},
        json_macro::json_from_sql,
        DatabaseError,
        DatabaseTypeError,
    },
    emojis::types::CustomEmoji,
    polls::types::{Poll, PollData},
    profiles::types::DbActorProfile,
};

#[derive(Clone, Debug, PartialEq)]
pub struct DbLanguage(Language);

impl DbLanguage {
    pub fn new(language: Language) -> Self {
        Self(language)
    }

    pub fn inner(&self) -> Language {
        self.0
    }

    pub(crate) fn from_str(code: &str) -> Self {
        // Some languages may be removed from the `Language` enum.
        // Return "undefined" in this case.
        let language = Language::from_639_3(code)
            .unwrap_or(Language::default());
        Self::new(language)
    }

    pub(crate) fn to_str(&self) -> &'static str {
        self.inner().to_639_3()
    }
}

impl<'a> FromSql<'a> for DbLanguage {
    fn from_sql(
        _: &Type,
        raw: &'a [u8],
    ) -> Result<Self, Box<dyn std::error::Error + Sync + Send>> {
        let language_code = text_from_sql(raw)?;
        let language = Self::from_str(language_code);
        Ok(language)
    }

    accepts!(BPCHAR);
}

impl ToSql for DbLanguage {
    fn to_sql(
        &self,
        _: &Type,
        out: &mut BytesMut,
    ) -> Result<IsNull, Box<dyn std::error::Error + Sync + Send>> {
        let language_code = self.to_str();
        text_to_sql(language_code, out);
        Ok(IsNull::No)
    }

    accepts!(BPCHAR);
    to_sql_checked!();
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ContentType {
    Markdown,
    Text,
    Html,
}

impl From<ContentType> for i16 {
    fn from(value: ContentType) -> i16 {
        match value {
            ContentType::Markdown => 1,
            ContentType::Text => 2,
            ContentType::Html => 3,
        }
    }
}

impl TryFrom<i16> for ContentType {
    type Error = DatabaseTypeError;

    fn try_from(value: i16) -> Result<Self, Self::Error> {
        let content_type = match value {
            1 => Self::Markdown,
            2 => Self::Text,
            3 => Self::Html,
            _ => return Err(DatabaseTypeError),
        };
        Ok(content_type)
    }
}

int_enum_from_sql!(ContentType);
int_enum_to_sql!(ContentType);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Visibility {
    Public,
    Direct,
    Followers,
    Subscribers,
    Conversation,
    Group,
}

impl Visibility {
    pub fn can_reply_with(
        self,
        visibility: Self,
        is_public_conversation: bool,
        is_same_author: bool,
    ) -> bool {
        let allowed = match self {
            Self::Public => {
                let mut allowed = vec![
                    Self::Public,
                    Self::Followers,
                ];
                if is_same_author {
                    allowed.push(Self::Subscribers);
                };
                allowed.push(Self::Direct);
                allowed
            },
            Self::Followers => {
                let mut allowed = vec![];
                if !is_public_conversation {
                    // `Conversation` replies are only allowed in limited conversations.
                    // In public conversations, `Conversation` is equivalent
                    // to `Public` and would lead to scope widening.
                    allowed.push(Self::Conversation);
                };
                if is_same_author {
                    allowed.push(Self::Followers);
                };
                allowed.push(Self::Direct);
                allowed
            },
            Self::Subscribers => {
                let mut allowed = vec![];
                if !is_public_conversation {
                    // `Conversation` replies are only allowed in limited conversations.
                    allowed.push(Self::Conversation);
                };
                allowed.push(Self::Direct);
                allowed
            },
            Self::Group => vec![
                Self::Conversation,
                Self::Direct,
            ],
            Self::Conversation => vec![
                Self::Conversation,
                Self::Direct,
            ],
            Self::Direct => vec![
                Self::Direct,
            ],
        };
        allowed.contains(&visibility)
    }
}

impl Default for Visibility {
    fn default() -> Self { Self::Public }
}

impl From<Visibility> for i16 {
    fn from(value: Visibility) -> i16 {
        match value {
            Visibility::Public => 1,
            Visibility::Direct => 2,
            Visibility::Followers => 3,
            Visibility::Subscribers => 4,
            Visibility::Conversation => 5,
            Visibility::Group => 6,
        }
    }
}

impl TryFrom<i16> for Visibility {
    type Error = DatabaseTypeError;

    fn try_from(value: i16) -> Result<Self, Self::Error> {
        let visibility = match value {
            1 => Self::Public,
            2 => Self::Direct,
            3 => Self::Followers,
            4 => Self::Subscribers,
            5 => Self::Conversation,
            6 => Self::Group,
            _ => return Err(DatabaseTypeError),
        };
        Ok(visibility)
    }
}

int_enum_from_sql!(Visibility);
int_enum_to_sql!(Visibility);

#[derive(FromSql)]
#[postgres(name = "post")]
pub struct Post {
    pub id: Uuid,
    pub author_id: Uuid,
    pub title: Option<String>,
    pub content: String,
    pub content_source: Option<String>,
    pub content_source_type: Option<ContentType>,
    pub language: Option<DbLanguage>,
    pub conversation_id: Option<Uuid>,
    pub in_reply_to_id: Option<Uuid>,
    pub repost_of_id: Option<Uuid>,
    repost_has_deprecated_ap_id: bool, // deprecated
    pub group_id: Option<Uuid>,
    pub visibility: Visibility,
    pub is_sensitive: bool,
    pub is_pinned: bool,
    pub reply_count: i32,
    pub reaction_count: i32,
    pub repost_count: i32,
    pub url: Option<String>,
    pub object_id: Option<String>,
    pub ipfs_cid: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: Option<DateTime<Utc>>, // edited at
}

#[derive(Clone, Deserialize)]
pub struct PostReaction {
    pub content: Option<String>,
    pub emoji: Option<CustomEmoji>,
    pub count: i32,
}

json_from_sql!(PostReaction);

// List of user's actions
#[derive(Clone)]
pub struct PostActions {
    pub liked: bool,
    pub reacted_with: Vec<String>,
    pub reposted: bool,
    pub bookmarked: bool,
    pub voted_for: Vec<String>,
    pub hidden: bool, // post from a muted user
    pub conversation_tracking_status: Option<TrackingStatus>,
    pub can_moderate_conversation: bool,
}

#[derive(Clone, Default)]
pub struct RelatedPosts {
    pub in_reply_to: Option<Box<PostDetailed>>,
    pub repost_of: Option<Box<PostDetailed>>,
    pub linked: Vec<PostDetailed>,
}

impl RelatedPosts {
    pub fn as_vec(&self) -> Vec<&PostDetailed> {
        let mut posts = vec![];
        if let Some(in_reply_to) = self.in_reply_to.as_deref() {
            posts.push(in_reply_to);
        };
        if let Some(repost_of) = self.repost_of.as_deref() {
            posts.push(repost_of);
        };
        posts.extend(&self.linked);
        posts
    }

    pub fn as_vec_mut(&mut self) -> Vec<&mut PostDetailed> {
        let mut posts = vec![];
        if let Some(in_reply_to) = self.in_reply_to.as_deref_mut() {
            posts.push(in_reply_to);
        };
        if let Some(repost_of) = self.repost_of.as_deref_mut() {
            posts.push(repost_of);
        };
        posts.extend(&mut self.linked);
        posts
    }
}

#[derive(Clone)]
pub struct PostDetailed {
    pub id: Uuid,
    pub author: DbActorProfile,
    pub title: Option<String>,
    pub content: String,
    pub content_source: Option<String>,
    pub content_source_type: Option<ContentType>,
    pub language: Option<Language>,
    pub conversation: Option<Conversation>,
    pub in_reply_to_id: Option<Uuid>,
    pub repost_of_id: Option<Uuid>,
    pub group: Option<DbActorProfile>,
    pub visibility: Visibility,
    pub is_sensitive: bool,
    pub is_pinned: bool,
    pub reply_count: i32,
    pub reaction_count: i32,
    pub repost_count: i32,
    pub poll: Option<Poll>,
    pub attachments: Vec<MediaAttachment>,
    pub mentions: Vec<DbActorProfile>,
    pub tags: Vec<String>,
    pub links: Vec<Uuid>,
    pub emojis: Vec<CustomEmoji>,
    pub reactions: Vec<PostReaction>,
    pub url: Option<String>,
    pub object_id: Option<String>,
    pub ipfs_cid: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: Option<DateTime<Utc>>,

    // These fields are not populated automatically
    // by functions in posts::queries module
    pub actions: Option<PostActions>,
    pub related_posts: Option<RelatedPosts>,
    // Might be set in get_thread
    pub parent_visible: bool,
}

impl PostDetailed {
    #[expect(clippy::too_many_arguments)]
    pub fn new(
        db_post: Post,
        db_author: DbActorProfile,
        maybe_conversation: Option<Conversation>,
        maybe_group: Option<DbActorProfile>,
        maybe_poll: Option<Poll>,
        db_attachments: Vec<MediaAttachment>,
        db_mentions: Vec<DbActorProfile>,
        db_tags: Vec<String>,
        db_links: Vec<Uuid>,
        db_emojis: Vec<CustomEmoji>,
        db_reactions: Vec<PostReaction>,
    ) -> Result<Self, DatabaseTypeError> {
        // Consistency checks
        db_author.check_consistency()?;
        if db_post.author_id != db_author.id {
            return Err(DatabaseTypeError);
        };
        if db_author.is_local() != db_post.object_id.is_none() {
            return Err(DatabaseTypeError);
        };
        if db_post.repost_of_id.is_none() && db_post.conversation_id.is_none() {
            return Err(DatabaseTypeError);
        };
        if db_post.repost_of_id.is_some() && (
            db_post.title.is_some() ||
            db_post.content.len() != 0 ||
            db_post.content_source.is_some() ||
            db_post.content_source_type.is_some() ||
            db_post.language.is_some() ||
            db_post.conversation_id.is_some() ||
            db_post.is_sensitive ||
            db_post.is_pinned ||
            db_post.in_reply_to_id.is_some() ||
            db_post.group_id.is_some() ||
            db_post.url.is_some() ||
            db_post.ipfs_cid.is_some() ||
            maybe_poll.is_some() ||
            !db_attachments.is_empty() ||
            !db_mentions.is_empty() ||
            !db_tags.is_empty() ||
            !db_links.is_empty() ||
            !db_emojis.is_empty() ||
            !db_reactions.is_empty()
        ) {
            return Err(DatabaseTypeError);
        };
        if let Some(conversation_id) = db_post.conversation_id {
            let Some(ref conversation) = maybe_conversation else {
                return Err(DatabaseTypeError);
            };
            if conversation.id != conversation_id {
                return Err(DatabaseTypeError);
            };
            if db_post.group_id != conversation.group_id {
                return Err(DatabaseTypeError);
            };
            if conversation.is_managed && conversation.object_id.is_some() {
                return Err(DatabaseTypeError);
            };
            if conversation.root_id == db_post.id
                && conversation.is_managed != db_post.object_id.is_none()
            {
                return Err(DatabaseTypeError);
            };
            if db_post.id == conversation.root_id
                && db_post.visibility == Visibility::Public
                && !conversation.is_public()
            {
                return Err(DatabaseTypeError);
            };
        } else if maybe_conversation.is_some() {
            return Err(DatabaseTypeError);
        };
        if db_post.visibility == Visibility::Group && db_post.group_id.is_none() {
            return Err(DatabaseTypeError);
        };
        if db_post.group_id != maybe_group.as_ref().map(|group| group.id) {
            return Err(DatabaseTypeError);
        };
        if let Some(ref poll) = maybe_poll {
            if poll.id != db_post.id {
                return Err(DatabaseTypeError);
            };
        };
        if db_author.is_local() {
            // Related media must be stored locally
            if !db_attachments.iter().all(|attachment| attachment.media.is_file()) {
                return Err(DatabaseTypeError);
            };
            if !db_emojis.iter().all(|emoji| emoji.image.is_file()) {
                return Err(DatabaseTypeError);
            };
        };
        let post = Self {
            id: db_post.id,
            author: db_author,
            title: db_post.title,
            content: db_post.content,
            content_source: db_post.content_source,
            content_source_type: db_post.content_source_type,
            language: db_post.language.map(|db_lang| db_lang.inner()),
            conversation: maybe_conversation,
            in_reply_to_id: db_post.in_reply_to_id,
            repost_of_id: db_post.repost_of_id,
            group: maybe_group,
            visibility: db_post.visibility,
            is_sensitive: db_post.is_sensitive,
            is_pinned: db_post.is_pinned,
            reply_count: db_post.reply_count,
            reaction_count: db_post.reaction_count,
            repost_count: db_post.repost_count,
            poll: maybe_poll,
            attachments: db_attachments,
            mentions: db_mentions,
            tags: db_tags,
            links: db_links,
            emojis: db_emojis,
            reactions: db_reactions,
            url: db_post.url,
            object_id: db_post.object_id,
            ipfs_cid: db_post.ipfs_cid,
            created_at: db_post.created_at,
            updated_at: db_post.updated_at,
            actions: None,
            related_posts: None,
            parent_visible: true,
        };
        Ok(post)
    }

    pub fn is_local(&self) -> bool {
        self.author.is_local()
    }

    pub fn is_public(&self) -> bool {
        matches!(self.visibility, Visibility::Public)
    }

    pub fn expect_conversation(&self) -> &Conversation {
        assert!(self.repost_of_id.is_none(), "should not be a repost");
        self.conversation
            .as_ref()
            .expect("conversation should not be null")
    }

    pub fn is_edited(
        &self,
        new_title: Option<&String>,
        new_content: &str,
        new_poll_data: Option<&PollData>,
        new_attachments: &[Uuid],
    ) -> bool {
        let current_title = self.title.as_ref();
        let current_content = &self.content;
        let current_poll_options: Option<Vec<_>> = self.poll.as_ref()
            .map(|poll| {
                poll.results.inner().iter()
                    .map(|result| &result.option_name)
                    .collect()

            });
        let new_poll_options = new_poll_data
            .map(|poll_data| {
                poll_data.results.iter()
                    .map(|result| &result.option_name)
                    .collect()
            });
        let current_attachments: Vec<_> = self.attachments.iter()
            .map(|attachment| attachment.id)
            .collect();
        let is_not_edited =
            current_title == new_title
            && current_content == new_content
            && current_poll_options == new_poll_options
            && current_attachments == new_attachments;
        !is_not_edited
    }

    pub fn expect_remote_object_id(&self) -> &str {
        self.object_id.as_ref().expect("object ID should be present")
    }

    pub fn expect_related_posts(&self) -> &RelatedPosts {
        self.related_posts.as_ref()
            .expect("related_posts field should be populated")
    }
}

impl TryFrom<&Row> for PostDetailed {
    type Error = DatabaseError;

    fn try_from(row: &Row) -> Result<Self, Self::Error> {
        let db_post: Post = row.try_get("post")?;
        let db_profile: DbActorProfile = row.try_get("post_author")?;
        // Data from subqueries
        let maybe_conversation: Option<Conversation> = row.try_get("conversation")?;
        let maybe_group: Option<DbActorProfile> = row.try_get("group")?;
        let maybe_poll: Option<Poll> = row.try_get("poll")?;
        let db_attachments: Vec<MediaAttachment> = row.try_get("attachments")?;
        let db_mentions: Vec<DbActorProfile> = row.try_get("mentions")?;
        let db_tags: Vec<String> = row.try_get("tags")?;
        let db_links: Vec<Uuid> = row.try_get("links")?;
        let db_emojis: Vec<CustomEmoji> = row.try_get("emojis")?;
        let db_reactions: Vec<PostReaction> = row.try_get("reactions")?;
        let post = Self::new(
            db_post,
            db_profile,
            maybe_conversation,
            maybe_group,
            maybe_poll,
            db_attachments,
            db_mentions,
            db_tags,
            db_links,
            db_emojis,
            db_reactions,
        )?;
        Ok(post)
    }
}

pub struct Repost {
    pub id: Uuid,
    pub author_id: Uuid,
    pub repost_of_id: Uuid,
    pub has_deprecated_ap_id: bool,
    pub visibility: Visibility,
}

impl TryFrom<&Row> for Repost {
    type Error = DatabaseError;

    fn try_from(row: &Row) -> Result<Self, Self::Error> {
        let db_post: Post = row.try_get("post")?;
        let Some(repost_of_id) = db_post.repost_of_id else {
            return Err(DatabaseTypeError.into());
        };
        let repost = Self {
            id: db_post.id,
            author_id: db_post.author_id,
            repost_of_id: repost_of_id,
            has_deprecated_ap_id: db_post.repost_has_deprecated_ap_id,
            visibility: db_post.visibility,
        };
        Ok(repost)
    }
}

pub enum PostContext {
    Top {
        group_id: Option<Uuid>,
        object_id: Option<String>, // usually a collection
        // Audience is empty if conversation is direct
        audience: Option<String>,
    },
    Reply {
        conversation_id: Uuid,
        in_reply_to_id: Uuid,
    },
    Repost {
        repost_of_id: Uuid,
    },
}

impl PostContext {
    pub(super) fn in_reply_to_id(&self) -> Option<Uuid> {
        match self {
            Self::Reply { in_reply_to_id, .. } => Some(*in_reply_to_id),
            _ => None,
        }
    }

    pub(super) fn repost_of_id(&self) -> Option<Uuid> {
        match self {
            Self::Repost { repost_of_id } => Some(*repost_of_id),
            _ => None,
        }
    }
}

#[cfg_attr(any(test, feature = "test-utils"), derive(Default))]
pub struct PostCreateData {
    pub id: Option<Uuid>,
    pub context: PostContext,
    pub title: Option<String>,
    pub content: String,
    pub content_source: Option<String>,
    pub content_source_type: Option<ContentType>,
    pub language: Option<Language>,
    pub visibility: Visibility,
    pub is_sensitive: bool,
    pub poll: Option<PollData>,
    pub attachments: Vec<Uuid>,
    pub mentions: Vec<Uuid>,
    pub tags: Vec<String>,
    pub links: Vec<Uuid>,
    pub emojis: Vec<Uuid>,
    pub url: Option<String>,
    pub object_id: Option<String>,
    pub created_at: DateTime<Utc>,
}

impl PostCreateData {
    pub(super) fn check_consistency(&self) -> Result<(), DatabaseTypeError> {
        if let PostContext::Top { ref object_id, ref audience, .. } = self.context {
            if object_id.is_some() && self.object_id.is_none() {
                return Err(DatabaseTypeError);
            };
            if audience.is_none() && self.visibility != Visibility::Direct {
                return Err(DatabaseTypeError);
            };
        };
        Ok(())
    }

    pub fn repost(
        repost_of_id: Uuid,
        visibility: Visibility,
        object_id: Option<String>,
    ) -> Self {
        Self {
            id: None,
            context: PostContext::Repost { repost_of_id },
            title: None,
            content: "".to_owned(),
            content_source: None,
            content_source_type: None,
            language: None,
            visibility: visibility,
            is_sensitive: false,
            poll: None,
            attachments: vec![],
            mentions: vec![],
            tags: vec![],
            links: vec![],
            emojis: vec![],
            url: None,
            object_id: object_id,
            created_at: Utc::now(),
        }
    }
}

#[cfg_attr(test, derive(Default))]
pub struct PostUpdateData {
    pub title: Option<String>,
    pub content: String,
    pub content_source: Option<String>,
    pub content_source_type: Option<ContentType>,
    pub language: Option<Language>,
    pub is_sensitive: bool,
    pub poll: Option<PollData>,
    pub attachments: Vec<Uuid>,
    pub mentions: Vec<Uuid>,
    pub tags: Vec<String>,
    pub links: Vec<Uuid>,
    pub emojis: Vec<Uuid>,
    pub url: Option<String>,
    pub updated_at: Option<DateTime<Utc>>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_language_parse_english() {
        let db_value = "eng";
        let language = DbLanguage::from_str(db_value);
        assert_eq!(language.inner(), Language::Eng);
        assert_eq!(language.to_str(), db_value);
    }

    #[test]
    fn test_language_parse_unsupported() {
        let db_value = "xyz";
        let language = DbLanguage::from_str(db_value);
        assert_eq!(language.inner(), Language::Und);
    }

    #[test]
    fn test_visibility_can_reply_with_followers() {
        use Visibility::*;
        // To Public
        assert_eq!(Public.can_reply_with(Followers, false, false), true);
        // Reply with Followers
        assert_eq!(Followers.can_reply_with(Followers, false, false), false);
        // Reply with Followers (same author)
        assert_eq!(Followers.can_reply_with(Followers, false, true), true);
        // Reply with Conversation
        assert_eq!(Followers.can_reply_with(Conversation, false, false), true);
        // Reply with Conversation (in public conversation)
        assert_eq!(Followers.can_reply_with(Conversation, true, false), false);
    }

    #[test]
    fn test_visibility_can_reply_with_subscribers() {
        use Visibility::*;
        // To Public
        assert_eq!(Public.can_reply_with(Subscribers, false, false), false);
        // To Public (same author)
        assert_eq!(Public.can_reply_with(Subscribers, false, true), true);
        // Reply with Subscribers
        assert_eq!(Subscribers.can_reply_with(Subscribers, false, false), false);
        // Reply with Subscribers (same author)
        assert_eq!(Subscribers.can_reply_with(Followers, false, true), false);
        // Reply with Conversation
        assert_eq!(Subscribers.can_reply_with(Conversation, false, false), true);
        // Reply with Conversation (in public conversation)
        assert_eq!(Subscribers.can_reply_with(Conversation, true, false), false);
    }

    #[test]
    fn test_post_is_edited() {
        let post = PostDetailed {
            content: "test".to_owned(),
            ..Default::default()
        };
        assert_eq!(post.is_edited(None, "test", None, &[]), false);
        assert_eq!(post.is_edited(None, "testX", None, &[]), true);
    }
}
