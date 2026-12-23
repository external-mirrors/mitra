use std::str::FromStr;

use apx_sdk::{
    addresses::WebfingerAddress,
    core::{
        did::Did,
        url::{
            ap_uri::is_ap_uri,
            canonical::CanonicalUri,
            hostname::encode_hostname,
            http_uri::normalize_http_url,
        },
    },
    utils::{get_core_type, CoreType},
};
use regex::Regex;

use mitra_activitypub::{
    authority::Authority,
    errors::HandlerError,
    importers::{
        get_post_by_object_id,
        get_profile_by_actor_id,
        import_actor,
        import_actor_by_webfinger_address,
        import_object,
        ApClient,
        FetcherContext,
    },
};
use mitra_adapters::dynamic_config::get_dynamic_config;
use mitra_config::Config;
use mitra_models::{
    accounts::types::UserAccountDetailed,
    database::{
        db_client_await,
        get_database_client,
        DatabaseClient,
        DatabaseConnectionPool,
        DatabaseError,
    },
    posts::{
        queries::search_posts,
        helpers::can_view_post,
        types::PostDetailed,
    },
    profiles::queries::{
        search_profiles,
        search_profiles_by_did_only,
        search_profiles_by_ethereum_address,
    },
    profiles::types::DbActorProfile,
    tags::queries::search_tags,
};
use mitra_services::{
    ethereum::utils::validate_ethereum_address,
};
use mitra_validators::{
    errors::ValidationError,
    profiles::validate_hostname,
};

const SEARCH_FETCHER_TIMEOUT: u64 = 15;

enum SearchQuery {
    Text(String),
    ProfileQuery(String, Option<String>),
    TagQuery(String),
    Url(String),
    WalletAddress(String),
    Did(Did),
    Unknown,
}

fn parse_url_query(query: &str) -> Result<String, ValidationError> {
    let url = if is_ap_uri(query) {
        query.to_string()
    } else {
        normalize_http_url(query)
            .map_err(ValidationError)?
    };
    Ok(url)
}

fn parse_profile_query(query: &str) ->
    Result<(String, Option<String>), ValidationError>
{
    // Only valid usernames are recognized
    // See also: USERNAME_RE in mitra_validators::profiles
    let acct_query_re =
        Regex::new(r"^(@|!|acct:)?(?P<username>[A-Za-z0-9\-\._]+)(@(?P<hostname>[^@\s]*))?$")
            .expect("regexp should be valid");
    let acct_query_caps = acct_query_re.captures(query)
        .ok_or(ValidationError("invalid profile query"))?;
    let username = acct_query_caps.name("username")
        .ok_or(ValidationError("invalid profile query"))?
        .as_str().to_string();
    let maybe_hostname = acct_query_caps.name("hostname")
        .map(|val| val.as_str())
        .filter(|val| !val.is_empty())
        // Normalize domain name
        .map(encode_hostname)
        .transpose()
        .map_err(|_| ValidationError("invalid domain name"))?;
    if let Some(ref hostname) = maybe_hostname {
        validate_hostname(hostname)?;
    };
    Ok((username, maybe_hostname))
}

fn parse_tag_query(query: &str) -> Result<String, ValidationError> {
    let tag_query_re = Regex::new(r"^#(?P<tag>\w+)$")
        .expect("regexp should be valid");
    let tag_query_caps = tag_query_re.captures(query)
        .ok_or(ValidationError("invalid tag query"))?;
    let tag = tag_query_caps.name("tag")
        .ok_or(ValidationError("invalid tag query"))?
        .as_str().to_string();
    Ok(tag)
}

fn parse_text_query(query: &str) -> Result<String, ValidationError> {
    let text_query_re = Regex::new(r"^>(?P<text>.+)$")
        .expect("regexp should be valid");
    let captures = text_query_re.captures(query)
        .ok_or(ValidationError("invalid text query"))?;
    let text = captures["text"].to_string();
    Ok(text)
}

fn parse_search_query(search_query: &str) -> SearchQuery {
    let search_query = search_query.trim();
    if let Ok(did) = Did::from_str(search_query) {
        return SearchQuery::Did(did);
    };
    if let Ok(url) = parse_url_query(search_query) {
        return SearchQuery::Url(url);
    };
    // TODO: support other currencies
    if validate_ethereum_address(&search_query.to_lowercase()).is_ok() {
        return SearchQuery::WalletAddress(search_query.to_string());
    };
    if let Ok(tag) = parse_tag_query(search_query) {
        return SearchQuery::TagQuery(tag);
    };
    if let Ok(text) = parse_text_query(search_query) {
        return SearchQuery::Text(text);
    };
    // Profile query may not start with @,
    // and should be tried after all others
    if let Ok((username, maybe_hostname)) = parse_profile_query(search_query) {
        return SearchQuery::ProfileQuery(username, maybe_hostname);
    };
    SearchQuery::Unknown
}

async fn search_profiles_or_import(
    ap_client: &ApClient,
    db_pool: &DatabaseConnectionPool,
    username: String,
    mut maybe_hostname: Option<String>,
    resolve: bool,
    limit: u16,
    offset: u16,
) -> Result<Vec<DbActorProfile>, DatabaseError> {
    if let Some(ref hostname) = maybe_hostname {
        if hostname == &ap_client.instance.webfinger_hostname() {
            // This is a local profile
            maybe_hostname = None;
        };
    };
    let mut profiles = search_profiles(
        db_client_await!(db_pool),
        &username,
        maybe_hostname.as_ref(),
        limit,
        offset,
    ).await?;
    if profiles.is_empty() && resolve {
        if let Some(hostname) = maybe_hostname {
            let webfinger_address =
                WebfingerAddress::new_unchecked(&username, &hostname);
            match import_actor_by_webfinger_address(
                ap_client,
                db_pool,
                &webfinger_address,
            ).await {
                Ok(profile) => {
                    profiles.push(profile);
                },
                Err(HandlerError::DatabaseError(db_error)) => {
                    // Propagate database errors
                    return Err(db_error);
                },
                Err(other_error) => {
                    log::warn!(
                        "failed to import profile {}: {}",
                        webfinger_address,
                        other_error,
                    );
                },
            };
        };
    };
    Ok(profiles)
}

enum SearchResult {
    Profile(DbActorProfile),
    Post(PostDetailed),
    None,
}

async fn find_cached_object_by_url(
    ap_client: &ApClient,
    db_pool: &DatabaseConnectionPool,
    url: &str,
) -> Result<SearchResult, DatabaseError> {
    let Ok(canonical_uri) = CanonicalUri::parse(url) else {
        return Ok(SearchResult::None);
    };
    let db_client = &**get_database_client(db_pool).await?;
    let authority = Authority::from(&ap_client.instance);
    match get_post_by_object_id(
        db_client,
        &authority,
        &canonical_uri,
    ).await {
        Ok(post) => Ok(SearchResult::Post(post)),
        Err(DatabaseError::NotFound(_)) => {
            match get_profile_by_actor_id(
                db_client,
                &authority,
                &canonical_uri,
            ).await {
                Ok(profile) => Ok(SearchResult::Profile(profile)),
                Err(DatabaseError::NotFound(_)) => Ok(SearchResult::None),
                Err(other_error) => Err(other_error),
            }
        },
        Err(other_error) => Err(other_error),
    }
}

async fn fetch_and_import_object(
    ap_client: &ApClient,
    db_pool: &DatabaseConnectionPool,
    url: &str,
) -> Result<SearchResult, HandlerError> {
    let http_uri = FetcherContext::default()
        .prepare_object_id(url)?;
    let object = ap_client.fetch_object(&http_uri).await?;
    let object_type = get_core_type(&object);
    let search_result = match object_type {
        CoreType::Object => {
            let post = import_object(ap_client, db_pool, object).await?;
            SearchResult::Post(post)
        },
        CoreType::Actor => {
            let profile = import_actor(ap_client, db_pool, object).await?;
            SearchResult::Profile(profile)
        },
        _ => SearchResult::None,
    };
    Ok(search_result)
}

type SearchResults = (Vec<DbActorProfile>, Vec<PostDetailed>, Vec<String>);

pub async fn search(
    config: &Config,
    current_user: &UserAccountDetailed,
    db_pool: &DatabaseConnectionPool,
    search_query: &str,
    limit: u16,
    offset: u16,
) -> Result<SearchResults, DatabaseError> {
    let mut profiles = vec![];
    let mut posts = vec![];
    let mut tags = vec![];
    let mut ap_client = ApClient::new_with_pool(config, db_pool).await?;
    ap_client.instance.federation.fetcher_timeout = SEARCH_FETCHER_TIMEOUT;
    match parse_search_query(search_query) {
        SearchQuery::Text(text) => {
            let db_client = &**get_database_client(db_pool).await?;
            posts = search_posts_only(
                current_user,
                db_client,
                &text,
                limit,
                offset,
            ).await?;
        },
        SearchQuery::ProfileQuery(username, maybe_hostname) => {
            profiles = search_profiles_or_import(
                &ap_client,
                db_pool,
                username,
                maybe_hostname,
                true,
                limit,
                offset,
            ).await?;
        },
        SearchQuery::TagQuery(tag) => {
            let db_client = &**get_database_client(db_pool).await?;
            tags = search_tags(
                db_client,
                &tag,
                limit,
                offset,
            ).await?;
        },
        SearchQuery::Url(url) => {
            let mut search_result = find_cached_object_by_url(
                &ap_client,
                db_pool,
                &url,
            ).await?;
            if matches!(search_result, SearchResult::None) {
                match fetch_and_import_object(
                    &ap_client,
                    db_pool,
                    &url,
                ).await {
                    Ok(import_result) => search_result = import_result,
                    Err(HandlerError::DatabaseError(db_error)) => return Err(db_error),
                    Err(other_error) => {
                        // LocalObject, FetchError, ValidationError, StorageError
                        log::warn!("{}", other_error);
                    },
                };
            };
            match search_result {
                SearchResult::Profile(profile) => {
                    profiles = vec![profile];
                },
                SearchResult::Post(post) => {
                    if can_view_post(
                        db_client_await!(db_pool),
                        Some(&current_user.profile),
                        &post,
                    ).await? {
                        posts = vec![post];
                    };
                },
                SearchResult::None => (),
            };
        },
        SearchQuery::WalletAddress(address) => {
            // Search by wallet address, assuming it's ethereum address
            // TODO: support other currencies
            let db_client = &**get_database_client(db_pool).await?;
            profiles = search_profiles_by_ethereum_address(
                db_client,
                &address,
                false,
            ).await?;
        },
        SearchQuery::Did(did) => {
            let db_client = &**get_database_client(db_pool).await?;
            profiles = search_profiles_by_did_only(
                db_client,
                &did,
            ).await?;
        },
        SearchQuery::Unknown => (), // ignore
    };
    Ok((profiles, posts, tags))
}

pub async fn search_profiles_only(
    config: &Config,
    db_pool: &DatabaseConnectionPool,
    search_query: &str,
    resolve: bool,
    limit: u16,
    offset: u16,
) -> Result<Vec<DbActorProfile>, DatabaseError> {
    let (username, maybe_hostname) = match parse_profile_query(search_query) {
        Ok(result) => result,
        Err(_) => return Ok(vec![]),
    };
    let mut ap_client = ApClient::new_with_pool(config, db_pool).await?;
    ap_client.instance.federation.fetcher_timeout = SEARCH_FETCHER_TIMEOUT;
    let profiles = search_profiles_or_import(
        &ap_client,
        db_pool,
        username,
        maybe_hostname,
        resolve,
        limit,
        offset,
    ).await?;
    Ok(profiles)
}

pub async fn search_posts_only(
    current_user: &UserAccountDetailed,
    db_client: &impl DatabaseClient,
    search_query: &str,
    limit: u16,
    offset: u16,
) -> Result<Vec<PostDetailed>, DatabaseError> {
    let fts_config = get_dynamic_config(db_client)
        .await?
        .default_fts_config;
    search_posts(
        db_client,
        &fts_config,
        search_query,
        current_user.id,
        limit,
        offset,
    ).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_profile_query() {
        let query = "@user";
        let (username, maybe_hostname) = parse_profile_query(query).unwrap();
        assert_eq!(username, "user");
        assert_eq!(maybe_hostname, None);
    }

    #[test]
    fn test_parse_profile_query_domain_empty() {
        let query = "@user@";
        let (username, maybe_hostname) = parse_profile_query(query).unwrap();
        assert_eq!(username, "user");
        assert_eq!(maybe_hostname, None);
    }

    #[test]
    fn test_parse_profile_query_domain_incomplete() {
        let query = "@user@social";
        let (username, maybe_hostname) = parse_profile_query(query).unwrap();
        assert_eq!(username, "user");
        assert_eq!(maybe_hostname.as_deref(), Some("social"));
    }

    #[test]
    fn test_parse_profile_query_group() {
        let query = "!group@example.com";
        let (username, maybe_hostname) = parse_profile_query(query).unwrap();
        assert_eq!(username, "group");
        assert_eq!(maybe_hostname.as_deref(), Some("example.com"));
    }

    #[test]
    fn test_parse_profile_query_acct_uri() {
        let query = "acct:user@social.example";
        let (username, maybe_hostname) = parse_profile_query(query).unwrap();
        assert_eq!(username, "user");
        assert_eq!(maybe_hostname.as_deref(), Some("social.example"));
    }

    #[test]
    fn test_parse_profile_query_idn() {
        let query = "@user_01@☕.example";
        let (username, maybe_hostname) = parse_profile_query(query).unwrap();
        assert_eq!(username, "user_01");
        assert_eq!(maybe_hostname.as_deref(), Some("xn--53h.example"));
    }

    #[test]
    fn test_parse_profile_query_invalid_hostname() {
        let query = "@user_01@social%example";
        let error = parse_profile_query(query).unwrap_err();
        assert_eq!(error.to_string(), "invalid domain name");
    }

    #[test]
    fn test_parse_tag_query() {
        let query = "#Activity";
        let tag = parse_tag_query(query).unwrap();

        assert_eq!(tag, "Activity");
    }

    #[test]
    fn test_parse_text_query() {
        let query = ">some text";
        let text = parse_text_query(query).unwrap();
        assert_eq!(text, "some text");
    }

    #[test]
    fn test_parse_search_query_single_word() {
        let query = "string";
        let result = parse_search_query(query);
        assert!(matches!(result, SearchQuery::ProfileQuery(_, _)));
    }

    #[test]
    fn test_parse_search_query_text() {
        let query = "some text";
        let result = parse_search_query(query);
        assert!(matches!(result, SearchQuery::Unknown));
    }

    #[test]
    fn test_parse_search_query_url() {
        let query = "https://social.example/notes/1";
        let result = parse_search_query(query);
        let SearchQuery::Url(parsed) = result else { unreachable!() };
        assert_eq!(parsed, query);
    }

    #[test]
    fn test_parse_search_query_ap_uri() {
        let query = "ap://did:key:z6MkvUie7gDQugJmyDQQPhMCCBfKJo7aGvzQYF2BqvFvdwx6/actor";
        let result = parse_search_query(query);
        let SearchQuery::Url(parsed) = result else { unreachable!() };
        assert_eq!(parsed, query);
    }

    #[test]
    fn test_parse_search_query_http_with_unicode() {
        let query = "https://zh.wikipedia.org/wiki/百分号编码";
        let result = parse_search_query(query);
        let SearchQuery::Url(parsed) = result else { unreachable!() };
        assert_eq!(parsed, "https://zh.wikipedia.org/wiki/%E7%99%BE%E5%88%86%E5%8F%B7%E7%BC%96%E7%A0%81");
    }
}
