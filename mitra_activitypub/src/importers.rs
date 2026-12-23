use std::collections::HashMap;

use apx_core::{
    crypto::{
        eddsa::generate_ed25519_key,
        rsa::generate_rsa_key,
    },
    url::{
        canonical::{CanonicalUri, NonCanonicalUri},
        http_uri::HttpUri,
    },
};
use apx_sdk::{
    addresses::WebfingerAddress,
    agent::FederationAgent,
    authentication::{
        verify_fetched_object,
        verify_portable_object,
    },
    deserialization::{deserialize_into_object_id_opt, object_to_id},
    fetch::{
        fetch_object,
        FetchedObject,
        FetchError,
        FetchObjectOptions,
    },
    utils::{get_core_type, CoreType},
};
use chrono::{TimeDelta, Utc};
use serde::{
    Deserialize,
    de::DeserializeOwned,
};
use serde_json::{Value as JsonValue};
use uuid::Uuid;

use mitra_config::{Config, Instance, Limits, RegistrationType};
use mitra_models::{
    accounts::{
        queries::{
            create_nomadic_account,
            get_managed_account_by_id,
            get_managed_account_by_username,
            get_nomadic_account_by_actor_id,
            get_user_by_id,
            get_user_by_name,
            is_valid_invite_code,
        },
        types::{
            BoxedManagedAccount,
            NomadicAccountData,
            NomadicAccountDetailed,
            UserAccountDetailed,
        },
    },
    database::{
        db_client_await,
        get_database_client,
        DatabaseClient,
        DatabaseConnectionPool,
        DatabaseError,
        DatabaseTypeError,
    },
    filter_rules::types::FilterAction,
    notifications::helpers::create_signup_notifications,
    posts::helpers::get_local_post_by_id,
    posts::queries::{
        get_remote_post_by_object_id,
        set_pinned_flag,
    },
    posts::types::PostDetailed,
    profiles::queries::{
        get_profile_by_acct,
        get_remote_profile_by_actor_id,
    },
    profiles::types::{DbActor, DbActorProfile},
};
use mitra_services::media::MediaStorage;
use mitra_validators::{
    errors::ValidationError,
};

use crate::{
    actors::handlers::{
        create_remote_profile,
        update_remote_profile,
        Actor,
    },
    agent::build_federation_agent,
    authority::Authority,
    errors::HandlerError,
    filter::FederationFilter,
    handlers::{
        activity::handle_activity,
        affiliation::{
            handle_affiliations,
            handle_fep_1b12_moderators,
        },
        note::{
            create_remote_post,
            update_remote_post,
            AttributedObjectJson,
        },
    },
    identifiers::{
        canonicalize_id,
        parse_local_actor_id,
        parse_local_object_id,
        UuidOrUsername,
    },
    ownership::{
        get_canonical_object_id,
        get_object_id,
        is_local_origin,
        verify_object_owner,
    },
    webfinger::perform_webfinger_query,
};

#[cfg(feature = "mini")]
use apx_sdk::core::url::common::Origin;

// Gateway pool for resolving 'ap' URIs
#[derive(Default)]
pub struct FetcherContext {
    gateways: Vec<String>,
}

impl FetcherContext {
    fn remove_gateway(&mut self, gateway_url: &str) -> () {
        self.gateways.retain(|url| url != gateway_url);
    }
}

impl From<Vec<String>> for FetcherContext {
    fn from(gateways: Vec<String>) -> Self {
        Self { gateways }
    }
}

impl From<&DbActor> for FetcherContext {
    fn from(db_actor: &DbActor) -> Self {
        Self { gateways: db_actor.gateways.clone() }
    }
}

impl FetcherContext {
    pub fn prepare_object_id(&mut self, object_id: &str) -> Result<String, FetchError> {
        let mut object_id = NonCanonicalUri::parse(object_id)
            .map_err(|_| FetchError::UrlError)?;
        if let NonCanonicalUri::Ap((maybe_gateway, ap_uri)) = &object_id {
            let mut gateways = vec![];
            if let Some(gateway) = maybe_gateway {
                gateways.push(gateway.to_string());
            };
            gateways.extend(ap_uri.gateways());
            // Gateway from compatible ID should be first
            for gateway in gateways.into_iter().rev() {
                if !self.gateways.contains(&gateway) {
                    self.gateways.insert(0, gateway);
                };
            };
        };
        if let NonCanonicalUri::Ap((ref mut maybe_gateway, _)) = object_id {
            // TODO: FEP-EF61: use random gateway
            if let Some(gateway) = self.gateways.first() {
                let gateway = HttpUri::parse(gateway.as_str())
                    .map_err(|_| FetchError::UrlError)?;
                maybe_gateway.replace(gateway);
            } else {
                return Err(FetchError::NoGateway);
            };
        };
        let http_uri = object_id.to_string();
        Ok(http_uri)
    }
}

#[derive(Clone)]
pub struct ApClient {
    pub instance: Instance,
    pub filter: FederationFilter,
    pub limits: Limits,
    pub media_storage: MediaStorage,
    pub as_user: Option<UserAccountDetailed>,
}

impl ApClient {
    pub async fn new(
        config: &Config,
        db_client: &impl DatabaseClient,
    ) -> Result<Self, DatabaseError> {
        let ap_client = Self {
            instance: config.instance(),
            filter: FederationFilter::init(db_client).await?,
            limits: config.limits.clone(),
            media_storage: MediaStorage::new(config),
            as_user: None,
        };
        Ok(ap_client)
    }

    pub async fn new_with_pool(
        config: &Config,
        db_pool: &DatabaseConnectionPool,
    ) -> Result<Self, DatabaseError> {
        let db_client = &**get_database_client(db_pool).await?;
        Self::new(config, db_client).await
    }

    pub fn agent(&self) -> FederationAgent {
        build_federation_agent(
            &self.instance,
            self.as_user.as_ref(),
        )
    }

    pub async fn fetch_object_raw(
        &self,
        object_id: &str,
        options: FetchObjectOptions,
    ) -> Result<FetchedObject, FetchError> {
        let agent = self.agent();
        let object = fetch_object(
            &agent,
            object_id,
            options,
        ).await?;
        Ok(object)
    }

    // Performs filtering before fetching
    pub async fn fetch_object<T: DeserializeOwned>(
        &self,
        object_id: &str,
    ) -> Result<T, HandlerError> {
        let hostname = HttpUri::parse(object_id)
            .map_err(|_| ValidationError("invalid HTTP URI"))?
            .hostname();
        if self.filter.is_action_required(
            hostname.as_str(),
            FilterAction::Reject,
        ) {
            let error_message = format!("request blocked: {}", object_id);
            return Err(HandlerError::Filtered(error_message));
        };
        let options = FetchObjectOptions::default();
        let object = self.fetch_object_raw(
            object_id,
            options,
        ).await?;
        #[cfg(feature = "mini")]
        let fep_ef61_trusted_origins = vec![self.instance.uri().to_string()];
        #[cfg(not(feature = "mini"))]
        let fep_ef61_trusted_origins = vec![];
        verify_fetched_object(&object, fep_ef61_trusted_origins)?;
        let object_json = object.extract_fragment()?;
        let object_id = get_object_id(&object_json)?;
        if is_local_origin(&self.instance, object_id) {
            return Err(HandlerError::LocalObject(object_id.to_owned()));
        };
        let object: T = serde_json::from_value(object_json)?;
        Ok(object)
    }
}

pub async fn get_profile_by_actor_id(
    db_client: &impl DatabaseClient,
    authority: &Authority,
    actor_id: &CanonicalUri,
) -> Result<DbActorProfile, DatabaseError> {
    let actor_id = actor_id.to_string();
    match parse_local_actor_id(authority, &actor_id) {
        Ok(UuidOrUsername::Uuid(user_id)) => {
            let user = get_user_by_id(db_client, user_id).await?;
            Ok(user.profile)
        },
        Ok(UuidOrUsername::Username(username)) => {
            let user = get_user_by_name(db_client, &username).await?;
            Ok(user.profile)
        },
        Err(_) => {
            // Remote actor
            get_remote_profile_by_actor_id(db_client, &actor_id).await
        },
    }
}

pub async fn get_user_by_actor_id(
    db_client: &impl DatabaseClient,
    authority: &Authority,
    actor_id: &CanonicalUri,
) -> Result<UserAccountDetailed, DatabaseError> {
    let actor_id = actor_id.to_string();
    match parse_local_actor_id(authority, &actor_id) {
        Ok(UuidOrUsername::Uuid(user_id)) => {
            get_user_by_id(db_client, user_id).await
        },
        Ok(UuidOrUsername::Username(username)) => {
            get_user_by_name(db_client, &username).await
        },
        Err(_) => Err(DatabaseError::NotFound("user")),
    }
}

pub async fn get_managed_account_by_actor_id(
    db_client: &impl DatabaseClient,
    authority: &Authority,
    actor_id: &CanonicalUri,
) -> Result<BoxedManagedAccount, DatabaseError> {
    let actor_id = actor_id.to_string();
    match parse_local_actor_id(authority, &actor_id) {
        Ok(UuidOrUsername::Uuid(user_id)) => {
            get_managed_account_by_id(db_client, user_id).await
        },
        Ok(UuidOrUsername::Username(username)) => {
            get_managed_account_by_username(db_client, &username).await
        },
        Err(_) => Err(DatabaseError::NotFound("user")),
    }
}

// Actor must be authenticated
pub async fn import_actor(
    ap_client: &ApClient,
    db_pool: &DatabaseConnectionPool,
    actor: JsonValue,
) -> Result<DbActorProfile, HandlerError> {
    let actor: Actor = serde_json::from_value(actor)?;
    #[cfg(not(feature = "mini"))]
    if actor.is_local(ap_client.instance.uri().origin())? {
        return Err(HandlerError::LocalObject(actor.id().to_owned()));
    };
    #[cfg(feature = "mini")]
    if actor.is_local(Origin::new_did(&ap_client.instance.fep_ef61_identity().to_string()))? {
        return Err(HandlerError::LocalObject(actor.id().to_owned()));
    };
    let canonical_actor_id = canonicalize_id(actor.id())?;
    let maybe_profile = get_remote_profile_by_actor_id(
        db_client_await!(db_pool), // dropped
        &canonical_actor_id.to_string(),
    ).await;
    let profile = match maybe_profile {
        Ok(profile) => {
            log::info!("re-fetched actor {}", actor.id());
            let profile_updated = update_remote_profile(
                ap_client,
                db_pool,
                profile,
                actor,
            ).await?;
            profile_updated
        },
        Err(DatabaseError::NotFound(_)) => {
            log::info!("fetched actor {}", actor.id());
            let profile = create_remote_profile(
                ap_client,
                db_pool,
                actor,
            ).await?;
            profile
        },
        Err(other_error) => return Err(other_error.into()),
    };
    Ok(profile)
}

async fn refresh_remote_profile(
    ap_client: &ApClient,
    db_pool: &DatabaseConnectionPool,
    profile: DbActorProfile,
    force: bool,
) -> Result<DbActorProfile, HandlerError> {
    let profile = if force ||
        profile.updated_at < Utc::now() - TimeDelta::days(1)
    {
        if profile.has_portable_account() {
            // Local nomadic accounts should not be refreshed
            return Ok(profile);
        };
        // Try to re-fetch actor profile
        let actor_data = profile.expect_actor_data();
        let mut context = FetcherContext::from(actor_data);
        // Don't re-fetch from local gateway
        context.remove_gateway(ap_client.instance.uri_str());
        let actor_http_url = context.prepare_object_id(&actor_data.id)?;
        match ap_client.fetch_object::<Actor>(&actor_http_url).await {
            Ok(actor) => {
                if canonicalize_id(actor.id())?.to_string() != actor_data.id {
                    log::warn!(
                        "ignoring actor ID change: {}",
                        actor_data.id,
                    );
                    return Ok(profile);
                };
                log::info!("re-fetched actor {}", actor_data.id);
                let profile_updated = update_remote_profile(
                    ap_client,
                    db_pool,
                    profile,
                    actor,
                ).await?;
                profile_updated
            },
            Err(error) => {
                // Ignore error and return stored profile
                log::warn!(
                    "failed to re-fetch {} ({})",
                    actor_data.id,
                    error,
                );
                profile
            },
        }
    } else {
        // Refresh is not needed
        profile
    };
    Ok(profile)
}

#[derive(Default)]
pub struct ActorIdResolver {
    only_remote: bool,
    include_automated_accounts: bool,
    force_refetch: bool,
}

impl ActorIdResolver {
    pub fn only_remote(mut self) -> Self {
        self.only_remote = true;
        self
    }

    pub fn include_automated_accounts(mut self) -> Self {
        self.include_automated_accounts = true;
        self
    }

    pub fn force_refetch(mut self) -> Self {
        self.force_refetch = true;
        self
    }

    // Possible errors:
    // - LocalObject: local URL
    // - FetchError: fetcher errors
    // - ValidationError: invalid actor key
    // - DatabaseError(DatabaseError::NotFound(_)): local actor not found
    // - DatabaseError: other database errors
    // - StorageError: filesystem errors
    // - Filtered: actor is blocked
    // N/A:
    // - ServiceError
    pub async fn resolve(
        &self,
        ap_client: &ApClient,
        db_pool: &DatabaseConnectionPool,
        actor_id: &str,
    ) -> Result<DbActorProfile, HandlerError> {
        let canonical_actor_id = canonicalize_id(actor_id)?;
        #[cfg(not(feature = "mini"))]
        if canonical_actor_id.origin() == ap_client.instance.uri().origin() {
            // Local ID
            if self.only_remote {
                return Err(HandlerError::LocalObject(actor_id.to_owned()));
            };
            let authority = Authority::from(&ap_client.instance);
            let profile = if self.include_automated_accounts {
                let account = get_managed_account_by_actor_id(
                    db_client_await!(db_pool),
                    &authority,
                    &canonical_actor_id,
                ).await?;
                account.profile().clone()
            } else {
                let account = get_user_by_actor_id(
                    db_client_await!(db_pool),
                    &authority,
                    &canonical_actor_id,
                ).await?;
                account.profile
            };
            return Ok(profile);
        };
        #[cfg(feature = "mini")]
        if canonical_actor_id.origin() == Origin::new_did(&ap_client.instance.fep_ef61_identity().to_string()) {
            // Local ID
            if self.only_remote {
                return Err(HandlerError::LocalObject(actor_id.to_owned()));
            };
            let authority = Authority::from(&ap_client.instance);
            let user = get_user_by_actor_id(
                db_client_await!(db_pool),
                &authority,
                &canonical_actor_id,
            ).await?;
            return Ok(user.profile);
        };
        // Remote ID
        let maybe_profile = get_remote_profile_by_actor_id(
            db_client_await!(db_pool), // dropped
            &canonical_actor_id.to_string(),
        ).await;
        let profile = match maybe_profile {
            Ok(profile) => {
                refresh_remote_profile(
                    ap_client,
                    db_pool,
                    profile,
                    self.force_refetch,
                ).await?
            },
            Err(DatabaseError::NotFound(_)) => {
                let actor: JsonValue = ap_client.fetch_object(actor_id).await?;
                import_actor(ap_client, db_pool, actor).await?
            },
            Err(other_error) => return Err(other_error.into()),
        };
        Ok(profile)
    }
}

// Returns true if error is not internal (should be logged as warning)
pub fn is_actor_importer_error(error: &HandlerError) -> bool {
    matches!(
        error,
        HandlerError::FetchError(_) |
            HandlerError::ValidationError(_) |
            HandlerError::DatabaseError(DatabaseError::NotFound(_)) |
            HandlerError::Filtered(_)
    )
}

pub async fn import_actor_by_webfinger_address(
    ap_client: &ApClient,
    db_pool: &DatabaseConnectionPool,
    webfinger_address: &WebfingerAddress,
) -> Result<DbActorProfile, HandlerError> {
    if webfinger_address.hostname() == ap_client.instance.webfinger_hostname() {
        return Err(HandlerError::LocalObject(webfinger_address.to_string()));
    };
    let agent = ap_client.agent();
    let actor_id = perform_webfinger_query(&agent, webfinger_address).await?;
    let actor: JsonValue = ap_client.fetch_object(&actor_id).await?;
    import_actor(ap_client, db_pool, actor).await
}

// Works with local profiles
pub async fn get_or_import_actor_by_webfinger_address(
    ap_client: &ApClient,
    db_pool: &DatabaseConnectionPool,
    webfinger_address: &WebfingerAddress,
) -> Result<DbActorProfile, HandlerError> {
    let instance = &ap_client.instance;
    let acct = webfinger_address.short_address(&instance.webfinger_hostname());
    let maybe_profile = get_profile_by_acct(
        db_client_await!(db_pool),
        &acct,
    ).await;
    let profile = match maybe_profile {
        Ok(profile) => {
            if profile.is_local() {
                profile
            } else {
                refresh_remote_profile(
                    ap_client,
                    db_pool,
                    profile,
                    false,
                ).await?
            }
        },
        Err(db_error @ DatabaseError::NotFound(_)) => {
            if webfinger_address.hostname() == instance.webfinger_hostname() {
                return Err(db_error.into());
            };
            import_actor_by_webfinger_address(
                ap_client,
                db_pool,
                webfinger_address,
            ).await?
        },
        Err(other_error) => return Err(other_error.into()),
    };
    Ok(profile)
}

pub async fn get_post_by_object_id(
    db_client: &impl DatabaseClient,
    authority: &Authority,
    object_id: &CanonicalUri,
) -> Result<PostDetailed, DatabaseError> {
    let object_id = object_id.to_string();
    match parse_local_object_id(authority, &object_id) {
        Ok(post_id) => {
            // Local post
            let post = get_local_post_by_id(db_client, post_id).await?;
            Ok(post)
        },
        Err(_) => {
            // Remote post
            let post = get_remote_post_by_object_id(db_client, &object_id).await?;
            Ok(post)
        },
    }
}

pub(crate) async fn import_post(
    ap_client: &ApClient,
    db_pool: &DatabaseConnectionPool,
    object_id: String,
    object_received: Option<AttributedObjectJson>,
    maybe_announced_by_group_id: Option<Uuid>,
) -> Result<PostDetailed, HandlerError> {
    let instance = &ap_client.instance;
    let authority = Authority::from(instance);

    let mut queue = vec![object_id]; // LIFO queue
    let mut fetch_count = 0;
    let mut maybe_object = object_received;
    let mut objects: Vec<AttributedObjectJson> = vec![];
    let mut redirects: HashMap<String, String> = HashMap::new();
    let mut posts = vec![];

    // Fetch ancestors by going through inReplyTo references
    // TODO: fetch replies too
    #[expect(clippy::while_let_loop)]
    loop {
        let object_id = match queue.pop() {
            Some(object_id) => {
                let db_client = &**get_database_client(db_pool).await?;
                if objects.iter().any(|object| object.id() == object_id) {
                    // Can happen due to redirections
                    log::warn!("loop detected");
                    maybe_object = None;
                    continue;
                };
                let canonical_object_id = canonicalize_id(&object_id)?;
                if let Ok(post_id) = parse_local_object_id(
                    &authority,
                    &canonical_object_id.to_string(),
                ) {
                    if objects.is_empty() {
                        // Initial object must not be local
                        return Err(HandlerError::LocalObject(object_id));
                    };
                    // Object is a local post
                    // Verify post exists, return error if it doesn't
                    get_local_post_by_id(db_client, post_id).await?;
                    continue;
                };
                match get_remote_post_by_object_id(
                    db_client,
                    &canonical_object_id.to_string(),
                ).await {
                    Ok(post) => {
                        // Object already fetched
                        if objects.len() == 0 {
                            // Return post corresponding to initial object ID
                            return Ok(post);
                        };
                        maybe_object = None;
                        continue;
                    },
                    Err(DatabaseError::NotFound(_)) => (),
                    Err(other_error) => return Err(other_error.into()),
                };
                object_id
            },
            None => {
                // No object to fetch
                break;
            },
        };
        let object = match maybe_object {
            Some(object) => {
                log::info!("object already fetched: {}", object.id());
                object
            },
            None => {
                if fetch_count >= instance.federation.fetcher_recursion_limit {
                    // TODO: create tombstone
                    return Err(FetchError::RecursionError.into());
                };
                let object: AttributedObjectJson =
                    ap_client.fetch_object(&object_id).await?;
                verify_object_owner(&object.value)?;
                log::info!("fetched object {}", object.id());
                fetch_count +=  1;
                object
            },
        };
        if object.id() != object_id {
            // ID of fetched object doesn't match requested ID
            if !objects.is_empty() {
                log::warn!("invalid reference: {object_id}");
            };
            // Add IDs to the map of redirects
            redirects.insert(object_id, object.id().to_owned());
            queue.push(object.id().to_owned());
            // Don't re-fetch object on the next iteration
            maybe_object = Some(object);
            continue;
        };
        if let Some(object_id) = object.in_reply_to() {
            // Fetch parent object on next iteration
            queue.push(object_id.to_owned());
        };
        for object_id in object.links() {
            // Fetch linked objects after fetching current thread
            queue.insert(0, object_id);
        };
        maybe_object = None;
        objects.push(object);
    };
    let initial_object_id = canonicalize_id(objects[0].id())?;

    // Objects are ordered according to their place in reply tree,
    // starting with the root
    objects.reverse();
    for object in objects {
        let object_id = canonicalize_id(object.id())?;
        let post = create_remote_post(
            ap_client,
            db_pool,
            object,
            &redirects,
            // Only initial object could be associated with an `Announce`
            maybe_announced_by_group_id
                .filter(|_| object_id == initial_object_id),
        ).await?;
        posts.push(post);
    };

    let initial_post = posts.into_iter()
        .find(|post| post.object_id.as_ref() == Some(&initial_object_id.to_string()))
        .expect("requested post should be among fetched objects");
    Ok(initial_post)
}

// Object must be authenticated
pub async fn import_object(
    ap_client: &ApClient,
    db_pool: &DatabaseConnectionPool,
    object: JsonValue,
) -> Result<PostDetailed, HandlerError> {
    let object: AttributedObjectJson = serde_json::from_value(object)?;
    let canonical_object_id = canonicalize_id(object.id())?;
    let maybe_post = get_remote_post_by_object_id(
        db_client_await!(db_pool),
        &canonical_object_id.to_string(),
    ).await;
    match maybe_post {
        Ok(post) => {
            update_remote_post(
                ap_client,
                db_pool,
                post,
                &object,
            ).await
        },
        Err(DatabaseError::NotFound(_)) => {
            import_post(
                ap_client,
                db_pool,
                object.id().to_owned(),
                Some(object),
                None, // no group
            ).await
        },
        Err(other_error) => Err(other_error.into())
    }
}

// Activity must be authenticated
pub async fn import_activity(
    config: &Config,
    ap_client: &ApClient,
    db_pool: &DatabaseConnectionPool,
    activity: JsonValue,
) -> Result<String, HandlerError> {
    handle_activity(
        config,
        ap_client,
        db_pool,
        &activity,
        true, // is authenticated
        None, // no recipient
        None, // no sender (activity was pulled)
    ).await
}

pub enum CollectionItem {
    Id(NonCanonicalUri),
    Trusted(JsonValue),
}

async fn fetch_collection(
    ap_client: &ApClient,
    collection_id: &str,
    limit: usize,
) -> Result<Vec<CollectionItem>, HandlerError> {
    // https://www.w3.org/TR/activitystreams-core/#collections
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Collection {
        id: NonCanonicalUri,
        first: Option<JsonValue>, // page can be embedded
        #[serde(default)]
        items: Vec<JsonValue>,
        #[serde(default)]
        ordered_items: Vec<JsonValue>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct CollectionPage {
        id: Option<NonCanonicalUri>,
        next: Option<JsonValue>,
        #[serde(default)]
        items: Vec<JsonValue>,
        #[serde(default)]
        ordered_items: Vec<JsonValue>,
    }

    let collection: Collection = ap_client.fetch_object(collection_id).await?;
    log::info!("fetched collection: {collection_id}");
    let mut items = [collection.items, collection.ordered_items].concat();

    let mut page_count = 0;
    if let Some(mut page_value) = collection.first {
        // Mastodon replies collection:
        // - First page contains self-replies
        // - Next page contains replies from others
        while items.len() < limit && page_count < 3 {
            let page = match page_value {
                JsonValue::String(page_id) => {
                    let page: CollectionPage =
                        ap_client.fetch_object(&page_id).await?;
                    log::info!(
                        "fetched collection page #{}: {}",
                        page_count + 1,
                        page_id,
                    );
                    page
                },
                _ => {
                    let page: CollectionPage =
                        serde_json::from_value(page_value.clone())?;
                    log::info!("collection page is embedded");
                    page
                },
            };
            if page.id.is_some_and(|page_id| {
                page_id.origin() != collection.id.origin()
            }) {
                let error =
                    ValidationError("collection page has different origin");
                return Err(error.into());
            };
            items.extend(page.items);
            items.extend(page.ordered_items);
            page_count += 1;
            if let Some(next_page_value) = page.next {
                page_value = next_page_value;
            } else {
                // No next page
                break;
            };
        };
    };
    let mut authenticated = vec![];
    for item_value in items.into_iter().take(limit) {
        let item_id = object_to_id(&item_value)
            .map(|id| NonCanonicalUri::parse(&id))
            .map_err(|_| ValidationError("invalid object ID"))?
            .map_err(|_| ValidationError("invalid object ID"))?;
        let item = match item_value {
            JsonValue::String(_) => CollectionItem::Id(item_id),
            _ => {
                #[cfg(feature = "mini")]
                if let Ok(http_uri) = HttpUri::parse(collection_id) {
                    if http_uri.origin() == ap_client.instance.uri().origin() {
                        // Trust the gateway, because some activities can't be fetched by ID
                        let item = CollectionItem::Trusted(item_value);
                        authenticated.push(item);
                        continue;
                    };
                };
                if item_id.origin() == collection.id.origin() {
                    // Can be trusted
                    CollectionItem::Trusted(item_value)
                } else {
                    CollectionItem::Id(item_id)
                }
            },
        };
        authenticated.push(item);
    };
    Ok(authenticated)
}

async fn fetch_collection_and_items(
    ap_client: &ApClient,
    collection_id: &str,
    limit: usize,
) -> Result<Vec<JsonValue>, HandlerError> {
    let items = fetch_collection(ap_client, collection_id, limit).await?;
    let mut authenticated = vec![];
    for item in items {
        let value = match item {
            CollectionItem::Id(item_id) => {
                match ap_client.fetch_object(&item_id.to_string()).await {
                    Ok(value) => value,
                    Err(error) => {
                        log::warn!("failed to fetch item ({error}): {item_id}");
                        continue;
                    },
                }
            },
            CollectionItem::Trusted(value) => value,
        };
        authenticated.push(value);
    };
    Ok(authenticated)
}

#[derive(Debug)]
pub enum CollectionItemType {
    Object,
    Actor,
    Activity,
}
pub enum CollectionOrder {
    Forward,
    Reverse,
}

pub struct CollectionItemResult {
    pub item: JsonValue,
    pub is_ok: bool,
}

pub async fn import_collection_with_failed(
    config: &Config,
    ap_client: &ApClient,
    db_pool: &DatabaseConnectionPool,
    collection_id: &str,
    maybe_item_type: Option<CollectionItemType>,
    order: CollectionOrder,
    limit: usize,
) -> Result<Vec<CollectionItemResult>, HandlerError> {
    let mut imported = vec![];
    let items = fetch_collection_and_items(
        ap_client,
        collection_id,
        limit,
    ).await?;
    let item_type = match &items[..] {
        [] => {
            log::info!("collection is empty");
            return Ok(imported);
        },
        [item, ..] => {
            log::info!("fetched {} items", items.len());
            if let Some(item_type) = maybe_item_type {
                item_type
            } else {
                match get_core_type(item) {
                    CoreType::Object => CollectionItemType::Object,
                    CoreType::Actor => CollectionItemType::Actor,
                    CoreType::Activity => CollectionItemType::Activity,
                    _ => return Err(ValidationError("unexpected item type").into()),
                }
            }
        },
    };
    log::info!("collection item type: {item_type:?}");
    let items = match order {
        CollectionOrder::Forward => items,
        CollectionOrder::Reverse => items.into_iter().rev().collect(),
    };
    #[cfg(feature = "mini")]
    let ap_client_no_user = {
        // Collection items will be fetched as the server actor.
        // NOTE: the signature will not be correct because the key is different
        let mut ap_client = ap_client.clone();
        ap_client.as_user = None;
        ap_client
    };
    #[cfg(feature = "mini")]
    let ap_client = &ap_client_no_user;
    for item in items {
        let item_id = get_object_id(&item)?.to_string();
        let item_clone = item.clone();
        let result = match item_type {
            CollectionItemType::Object => {
                log::info!("importing object {item_id}");
                // TODO: don't return ID
                import_object(ap_client, db_pool, item).await
                    .map(|post| post.expect_remote_object_id().to_owned())
            },
            CollectionItemType::Actor => {
                log::info!("importing actor {item_id}");
                import_actor(ap_client, db_pool, item).await
                    .map(|profile| profile.expect_remote_actor_id().to_owned())
            },
            CollectionItemType::Activity => {
                log::info!("importing activity {item_id}");
                import_activity(config, ap_client, db_pool, item).await
            },
        };
        match result {
            Ok(_) => {
                imported.push(CollectionItemResult { item: item_clone, is_ok: true });
            },
            Err(error) => {
                log::warn!("failed to process item ({error}): {item_id}");
                imported.push(CollectionItemResult { item: item_clone, is_ok: true });
            },
        };
    };
    Ok(imported)
}

pub async fn import_collection(
    config: &Config,
    ap_client: &ApClient,
    db_pool: &DatabaseConnectionPool,
    collection_id: &str,
    maybe_item_type: Option<CollectionItemType>,
    order: CollectionOrder,
    limit: usize,
) -> Result<Vec<String>, HandlerError> {
    let results = import_collection_with_failed(
        config,
        ap_client,
        db_pool,
        collection_id,
        maybe_item_type,
        order,
        limit,
    ).await?;
    let imported = results.into_iter()
        .filter(|result| result.is_ok)
        .map(|result| {
            get_canonical_object_id(&result.item)
                .map(|id| id.to_string())
        })
        .collect::<Result<Vec<_>, ValidationError>>()?;
    Ok(imported)
}

pub(crate) async fn import_from_outbox(
    config: &Config,
    db_pool: &DatabaseConnectionPool,
    actor_id: &str,
    limit: usize,
) -> Result<(), HandlerError> {
    let ap_client = ApClient::new_with_pool(config, db_pool).await?;
    let profile = get_remote_profile_by_actor_id(
        db_client_await!(db_pool),
        actor_id,
    ).await?;
    let actor_data = profile.expect_actor_data();
    let mut context = FetcherContext::from(actor_data);
    let outbox_url = context.prepare_object_id(&actor_data.outbox)?;
    import_collection(
        config,
        &ap_client,
        db_pool,
        &outbox_url,
        Some(CollectionItemType::Activity),
        CollectionOrder::Reverse,
        limit,
    ).await?;
    Ok(())
}

pub async fn import_featured(
    config: &Config,
    db_pool: &DatabaseConnectionPool,
    actor_id: &str,
    limit: usize,
) -> Result<(), HandlerError> {
    let ap_client = ApClient::new_with_pool(config, db_pool).await?;
    let profile = get_remote_profile_by_actor_id(
        db_client_await!(db_pool),
        actor_id,
    ).await?;
    let actor_data = profile.expect_actor_data();
    let Some(featured_id) = actor_data.featured.as_ref() else {
        log::warn!("actor doesn't have 'featured' collection");
        return Ok(());
    };
    let mut context = FetcherContext::from(actor_data);
    let featured_url = context.prepare_object_id(featured_id)?;
    let imported = import_collection(
        config,
        &ap_client,
        db_pool,
        &featured_url,
        Some(CollectionItemType::Object),
        CollectionOrder::Forward,
        limit,
    ).await?;
    let db_client = &**get_database_client(db_pool).await?;
    for object_id in imported {
        match get_remote_post_by_object_id(db_client, &object_id).await {
            Ok(post) => {
                set_pinned_flag(db_client, post.id, true).await?;
            },
            Err(DatabaseError::NotFound(_)) => {
                log::warn!("imported post not found in the database");
            },
            Err(other_error) => return Err(other_error.into()),
        };
    };
    Ok(())
}

// https://codeberg.org/silverpill/feps/src/branch/main/f228/fep-f228.md
pub(crate) async fn import_replies(
    config: &Config,
    db_pool: &DatabaseConnectionPool,
    object_id: &str,
    use_context: bool,
    limit: usize,
) -> Result<(), HandlerError> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct ConversationItem {
        #[serde(default, deserialize_with = "deserialize_into_object_id_opt")]
        context_history: Option<String>,
        #[serde(default, deserialize_with = "deserialize_into_object_id_opt")]
        context: Option<String>,
        #[serde(default, deserialize_with = "deserialize_into_object_id_opt")]
        replies: Option<String>,
    }

    let ap_client = ApClient::new_with_pool(config, db_pool).await?;
    let object: ConversationItem = ap_client.fetch_object(object_id).await?;
    let (collection_id, item_type) = if use_context {
        if let Some(collection_id) = object.context_history {
            log::info!("reading 'contextHistory' collection");
            // Conversation container
            (collection_id, CollectionItemType::Activity)
        } else if let Some(collection_id) = object.context {
            log::info!("reading 'context' collection");
            (collection_id, CollectionItemType::Object)
        } else {
            return Err(ValidationError("object doesn't have context").into());
        }
    } else if let Some(collection_id) = object.replies {
        log::info!("reading 'replies' collection");
        (collection_id, CollectionItemType::Object)
    } else {
        log::info!("object doesn't have replies");
        return Ok(());
    };
    import_collection(
        config,
        &ap_client,
        db_pool,
        &collection_id,
        Some(item_type),
        CollectionOrder::Forward,
        limit,
    ).await?;
    Ok(())
}

pub async fn import_affiliations(
    config: &Config,
    db_pool: &DatabaseConnectionPool,
    group_actor_id: &str,
    limit: usize,
) -> Result<(), HandlerError> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Actor {
        affiliations: Option<NonCanonicalUri>,
        // FEP-1b12 "moderators"
        attributed_to: Option<NonCanonicalUri>,
    }

    let ap_client = ApClient::new_with_pool(config, db_pool).await?;
    let group = get_remote_profile_by_actor_id(
        db_client_await!(db_pool),
        group_actor_id,
    ).await?;
    let actor_data = group.expect_actor_data();
    let mut context = FetcherContext::from(actor_data);
    let actor_http_uri = context.prepare_object_id(&actor_data.id)?;
    let actor: Actor = ap_client.fetch_object(&actor_http_uri).await?;
    if let Some(collection_id) = actor.affiliations {
        let http_uri = context.prepare_object_id(&collection_id.to_string())?;
        let items = fetch_collection_and_items(&ap_client, &http_uri, limit).await?;
        handle_affiliations(&ap_client, db_pool, group.id, items).await?;
    } else if let Some(collection_id) = actor.attributed_to {
        let http_uri = context.prepare_object_id(&collection_id.to_string())?;
        let items = fetch_collection(&ap_client, &http_uri, limit).await?;
        handle_fep_1b12_moderators(&ap_client, db_pool, group.id, items).await?;
    } else {
        log::info!("group has no affiliated actors: {group_actor_id}");
        return Ok(());
    };
    Ok(())
}

pub async fn register_portable_actor(
    config: &Config,
    db_pool: &DatabaseConnectionPool,
    actor_json: JsonValue,
    maybe_invite_code: Option<String>,
) -> Result<(NomadicAccountDetailed, bool), HandlerError> {
    verify_portable_object(&actor_json)
        .map_err(|error| {
            log::warn!("{error}");
            ValidationError("invalid portable actor")
        })?;
    let actor: Actor = serde_json::from_value(actor_json.clone())?;
    let canonical_actor_id = canonicalize_id(actor.id())?;
    match get_nomadic_account_by_actor_id(
        db_client_await!(db_pool),
        &canonical_actor_id.to_string(),
    ).await {
        Ok(account) => return Ok((account, false)), // return keys
        Err(DatabaseError::NotFound(_)) => (), // continue registration
        Err(other_error) => return Err(other_error.into()),
    };
    let maybe_invite_code = match config.registration.registration_type {
        RegistrationType::Open if !config.instance().federation.enabled => None,
        _ => {
            let invite_code = maybe_invite_code
                .ok_or(ValidationError("invite code is required"))?;
            if !is_valid_invite_code(
                db_client_await!(db_pool),
                &invite_code,
            ).await? {
                return Err(ValidationError("invalid invite code").into());
            };
            Some(invite_code)
        },
    };
    // Create or update profile
    let ap_client = ApClient::new_with_pool(config, db_pool).await?;
    let maybe_profile = get_remote_profile_by_actor_id(
        db_client_await!(db_pool), // dropped
        &canonical_actor_id.to_string(),
    ).await;
    let profile = match maybe_profile {
        Ok(profile) => {
            log::warn!(
                "profile of portable actor already exists: {}",
                profile.id,
            );
            let profile_updated = update_remote_profile(
                &ap_client,
                db_pool,
                profile,
                actor,
            ).await?;
            profile_updated
        },
        Err(DatabaseError::NotFound(_)) => {
            let profile = create_remote_profile(
                &ap_client,
                db_pool,
                actor,
            ).await?;
            profile
        },
        Err(other_error) => return Err(other_error.into()),
    };
    // Create account
    let rsa_secret_key = generate_rsa_key()
        .map_err(|_| DatabaseError::from(DatabaseTypeError))?;
    let ed25519_secret_key = generate_ed25519_key();
    let account_data = NomadicAccountData {
        profile_id: profile.id,
        rsa_secret_key: rsa_secret_key,
        ed25519_secret_key: ed25519_secret_key,
        invite_code: maybe_invite_code,
    };
    let db_client = &mut **get_database_client(db_pool).await?;
    let account = create_nomadic_account(db_client, account_data).await?;
    create_signup_notifications(db_client, account.id).await?;
    Ok((account, true))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_fetcher_context() {
        let gateways = vec!["https://gateway.example".to_owned()];
        let actor_id = "https://social.example/.well-known/apgateway/did:key:z6MkvUie7gDQugJmyDQQPhMCCBfKJo7aGvzQYF2BqvFvdwx6/actor";
        let mut context = FetcherContext::from(gateways);
        let http_url = context.prepare_object_id(actor_id).unwrap();
        assert_eq!(http_url, actor_id);
        let object_id = "ap://did:key:z6MkvUie7gDQugJmyDQQPhMCCBfKJo7aGvzQYF2BqvFvdwx6/objects/1";
        let http_url = context.prepare_object_id(object_id).unwrap();
        assert_eq!(
            http_url,
            "https://social.example/.well-known/apgateway/did:key:z6MkvUie7gDQugJmyDQQPhMCCBfKJo7aGvzQYF2BqvFvdwx6/objects/1",
        );
    }

    #[test]
    fn test_fetcher_context_prepare_with_collection_query_params() {
        let gateways = vec![];
        let page_id = "https://social.example/.well-known/apgateway/did:key:z6MkvUie7gDQugJmyDQQPhMCCBfKJo7aGvzQYF2BqvFvdwx6/collection?page=1";
        let mut context = FetcherContext::from(gateways);
        let http_url = context.prepare_object_id(page_id).unwrap();
        assert_eq!(http_url, page_id);
    }

    #[test]
    fn test_fetcher_context_prepare_with_gateways_query_parameter() {
        let object_id = "ap://did:key:z6MkvUie7gDQugJmyDQQPhMCCBfKJo7aGvzQYF2BqvFvdwx6/objects/1?gateways=https%3A%2F%2Fgateway.example";
        let mut context = FetcherContext::default();
        let http_uri = context.prepare_object_id(object_id).unwrap();
        assert_eq!(
            http_uri,
            "https://gateway.example/.well-known/apgateway/did:key:z6MkvUie7gDQugJmyDQQPhMCCBfKJo7aGvzQYF2BqvFvdwx6/objects/1?gateways=https%3A%2F%2Fgateway.example",
        );
    }

    #[test]
    fn test_actor_id_resolver_default() {
        let resolver = ActorIdResolver::default();
        assert_eq!(resolver.only_remote, false);
        assert_eq!(resolver.force_refetch, false);
        let resolver = resolver.only_remote();
        assert_eq!(resolver.only_remote, true);
    }
}
