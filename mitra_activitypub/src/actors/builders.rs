use apx_core::{
    crypto::common::KeySerializationError,
    url::canonical::NonCanonicalUri,
};
use chrono::{DateTime, Utc};
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::{Value as JsonValue};

use mitra_config::Instance;
use mitra_models::{
    accounts::types::ManagedAccount,
    groups::types::GroupType,
    profiles::types::{
        ActorType,
        DbActor,
        DbActorProfile,
        IdentityProofType,
    },
};
use mitra_services::media::MediaServer;

use crate::{
    authority::{Authority, AuthorityRoot},
    builders::{
        affiliation::{
            AFFILIATION_NONE,
            AFFILIATION_MEMBER,
        },
        emoji::{build_emoji, Emoji},
    },
    contexts::{
        Context,
        AP_CONTEXT,
        MASTODON_CONTEXT,
        MITRA_CONTEXT,
        SCHEMA_ORG_CONTEXT,
        W3C_CID_CONTEXT,
        W3ID_DATA_INTEGRITY_CONTEXT,
        W3ID_SECURITY_CONTEXT,
    },
    identifiers::{
        local_actor_id,
        local_actor_id_canonical,
        local_administrators_collection_path,
        local_affiliations_collection_path,
        local_instance_actor_id,
        LocalActorCollection,
    },
    keys::{Multikey, PublicKeyPem},
    vocabulary::{
        APPLICATION,
        GROUP,
        IMAGE,
        PERSON,
        SERVICE,
    },
};

use super::attachments::{
    attach_extra_field,
    attach_payment_option,
};

#[cfg(feature = "mini")]
use {
    apx_sdk::core::{
        crypto::{
            common::PublicKey,
            eddsa::{
                ed25519_public_key_from_bytes,
                ed25519_public_key_from_secret_key,
            },
            rsa::{
                rsa_public_key_from_pkcs1_der,
                RsaPublicKey,
            },
        },
    },
    mitra_models::profiles::types::PublicKeyType,
};

fn build_actor_context() -> Context {
    Context {
        vec: vec![
            AP_CONTEXT,
            W3C_CID_CONTEXT,
            W3ID_SECURITY_CONTEXT,
            W3ID_DATA_INTEGRITY_CONTEXT,
        ],
        map: IndexMap::from([
            ("manuallyApprovesFollowers", "as:manuallyApprovesFollowers"),
            ("schema", SCHEMA_ORG_CONTEXT),
            ("PropertyValue", "schema:PropertyValue"),
            ("value", "schema:value"),
            ("toot", MASTODON_CONTEXT),
            ("discoverable", "toot:discoverable"),
            ("featured", "toot:featured"),
            ("Emoji", "toot:Emoji"),
            ("mitra", MITRA_CONTEXT),
            ("subscribers", "mitra:subscribers"),
            ("VerifiableIdentityStatement", "mitra:VerifiableIdentityStatement"),
            ("MitraJcsEip191Signature2022", "mitra:MitraJcsEip191Signature2022"),
            ("gateways", "mitra:gateways"),
            ("implements", "mitra:implements"),
            // Workarounds for MitraJcsEip191Signature2022
            // (not required for DataIntegrityProof)
            ("proofValue", "sec:proofValue"),
            ("proofPurpose", "sec:proofPurpose"),
            // With DID context:
            // "Invalid JSON-LD syntax; tried to redefine a protected term."
            //("verificationMethod", "sec:verificationMethod"),
        ]),
    }
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActorImage {
    #[serde(rename = "type")]
    pub object_type: String,
    pub url: String,
    pub media_type: Option<String>,
}

#[derive(Serialize)]
struct ApplicationFeature {
    name: &'static str,
    href: &'static str,
}

#[derive(Serialize)]
struct Application {
    #[serde(rename = "type")]
    object_type: &'static str,
    implements: Vec<ApplicationFeature>,
}

impl Application {
    fn new() -> Self {
        let rfc9421 = ApplicationFeature {
            name: "RFC-9421: HTTP Message Signatures",
            href: "https://datatracker.ietf.org/doc/html/rfc9421",
        };
        let rfc9421_ed25519 = ApplicationFeature {
            name: "RFC-9421 signatures using the Ed25519 algorithm",
            href: "https://datatracker.ietf.org/doc/html/rfc9421#name-eddsa-using-curve-edwards25",
        };
        let rfc9421_mldsa44 = ApplicationFeature {
            name: "RFC-9421 signatures using the ml-dsa-44 algorithm",
            href: "https://c2sp.org/httpsig-pq@v1.0.0#ml-dsa-44",
        };
        Self {
            object_type: APPLICATION,
            implements: vec![
                rfc9421,
                rfc9421_ed25519,
                rfc9421_mldsa44,
            ],
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Actor {
    #[serde(rename = "@context")]
    _context: Context,

    pub id: String,

    #[serde(rename = "type")]
    object_type: String,

    preferred_username: String,

    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,

    inbox: String,
    outbox: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    followers: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    following: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    subscribers: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    featured: Option<String>,

    #[serde(skip_serializing_if = "Option::is_none")]
    affiliations: Option<NonCanonicalUri>,
    #[serde(skip_serializing_if = "Option::is_none")]
    attributed_to: Option<NonCanonicalUri>,
    #[serde(skip_serializing_if = "Option::is_none")]
    can_view: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    can_create: Option<&'static str>,

    #[serde(skip_serializing_if = "Vec::is_empty")]
    assertion_method: Vec<Multikey>,

    #[serde(skip_serializing_if = "Option::is_none")]
    public_key: Option<PublicKeyPem>,

    #[serde(skip_serializing_if = "Vec::is_empty")]
    implements: Vec<ApplicationFeature>,
    #[serde(skip_serializing_if = "Option::is_none")]
    generator: Option<Application>,

    #[serde(skip_serializing_if = "Option::is_none")]
    icon: Option<ActorImage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    image: Option<ActorImage>,

    #[serde(skip_serializing_if = "Option::is_none")]
    summary: Option<String>,

    #[serde(skip_serializing_if = "Vec::is_empty")]
    also_known_as: Vec<String>,

    #[serde(skip_serializing_if = "Vec::is_empty")]
    attachment: Vec<JsonValue>,

    #[serde(skip_serializing_if = "Vec::is_empty")]
    tag: Vec<Emoji>,

    manually_approves_followers: bool,
    // https://docs.joinmastodon.org/spec/activitypub/#discoverable
    discoverable: bool,

    #[serde(skip_serializing_if = "Option::is_none")]
    url: Option<String>,

    #[serde(skip_serializing_if = "Option::is_none")]
    published: Option<DateTime<Utc>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    updated: Option<DateTime<Utc>>,

    // Required for FEP-ef61
    #[serde(skip_serializing_if = "Vec::is_empty")]
    gateways: Vec<String>,
}

// All identifiers are canonical
pub(crate) fn local_actor_data(
    authority_root: &AuthorityRoot,
    profile: &DbActorProfile,
) -> DbActor {
    let actor_id = local_actor_id_canonical(
        authority_root,
        profile.id,
        &profile.username,
    ).to_string();
    let actor_type = match profile.actor_type {
        ActorType::Automated => SERVICE,
        ActorType::Group => GROUP,
        _ => PERSON,
    };
    // TODO: replace all String fields with CanonicalUri
    DbActor {
        object_type: actor_type.to_owned(),
        id: actor_id.clone(),
        inbox: LocalActorCollection::Inbox.of(&actor_id),
        shared_inbox: None,
        outbox: LocalActorCollection::Outbox.of(&actor_id),
        followers: Some(LocalActorCollection::Followers.of(&actor_id)),
        subscribers: Some(LocalActorCollection::Subscribers.of(&actor_id)),
        featured: Some(LocalActorCollection::Featured.of(&actor_id)),
        fep_1b12_administrators: profile.is_group()
            .then_some(local_administrators_collection_path(profile.id)
                .build_canonical(authority_root)),
        url: None,
        gateways: vec![],
        #[expect(deprecated)]
        public_key: None,
    }
}

pub fn build_local_actor(
    authority: &Authority,
    media_server: &MediaServer,
    account: &impl ManagedAccount,
) -> Result<Actor, KeySerializationError> {
    let id_builder = authority.id_builder();
    let server_uri = authority.expect_server_uri();
    let profile = account.profile();
    let actor_data = local_actor_data(authority.root(), profile);
    let actor_id = id_builder.build_string_unchecked(&actor_data.id);
    // TODO: add to actor data?
    let following = LocalActorCollection::Following.of(&actor_data.id);
    let (maybe_affiliations, maybe_administrators) = if account.profile().is_group() {
        let affiliations_path = local_affiliations_collection_path(account.id());
        let administrators_path = local_administrators_collection_path(account.id());
        (
            Some(authority.build_id_from_path(affiliations_path)),
            Some(authority.build_id_from_path(administrators_path)),
        )
    } else {
        (None, None)
    };

    #[cfg(not(feature = "mini"))]
    let public_key_pem =
        PublicKeyPem::new_local(&actor_id, account.rsa_secret_key())?;
    #[cfg(not(feature = "mini"))]
    let maybe_public_key_pem = Some(public_key_pem);
    #[cfg(not(feature = "mini"))]
    let verification_methods = vec![
        Multikey::new_rsa_local(&actor_id, account.rsa_secret_key())?,
        Multikey::new_ed25519_local(&actor_id, &account.ed25519_secret_key())?,
    ];

    #[cfg(feature = "mini")]
    let mut maybe_public_key_pem = None;
    #[cfg(feature = "mini")]
    let mut verification_methods = vec![
        // Client keys
        Multikey::new(
            format!("{}#main-key", actor_data.id),
            id_builder.build_string_unchecked(&actor_data.id),
            PublicKey::Rsa(RsaPublicKey::from(account.rsa_secret_key())),
        )?,
        Multikey::new(
            format!("{}#ed25519-key", actor_data.id),
            id_builder.build_string_unchecked(&actor_data.id),
            PublicKey::Ed25519(ed25519_public_key_from_secret_key(&account.ed25519_secret_key())),
        )?,
    ];
    #[cfg(feature = "mini")]
    if let Some(gateway_rsa_actor_key) = profile.public_keys.inner()
        .iter()
        .find(|db_key| db_key.key_type == PublicKeyType::RsaPkcs1)
    {
        // TODO: store hostname of each key to support multiple gateways
        let gateway_rsa_public_key =
            rsa_public_key_from_pkcs1_der(&gateway_rsa_actor_key.key_data)?;
        let public_key_pem = PublicKeyPem::new(
            id_builder.build_string_unchecked(&gateway_rsa_actor_key.id),
            id_builder.build_string_unchecked(&actor_data.id),
            PublicKey::Rsa(gateway_rsa_public_key.clone()),
        )?;
        maybe_public_key_pem = Some(public_key_pem);
        let multikey_gateway_rsa = Multikey::new(
            id_builder.build_string_unchecked(&gateway_rsa_actor_key.id),
            id_builder.build_string_unchecked(&actor_data.id),
            PublicKey::Rsa(gateway_rsa_public_key),
        )?;
        verification_methods.push(multikey_gateway_rsa);
    };
    #[cfg(feature = "mini")]
    if let Some(gateway_ed25519_actor_key) = profile.public_keys.inner()
        .iter()
        .find(|db_key| db_key.key_type == PublicKeyType::Ed25519)
    {
        let gateway_ed25519_public_key =
            ed25519_public_key_from_bytes(&gateway_ed25519_actor_key.key_data)?;
        let multikey_gateway_ed25519 = Multikey::new(
            id_builder.build_string_unchecked(&gateway_ed25519_actor_key.id),
            id_builder.build_string_unchecked(&actor_data.id),
            PublicKey::Ed25519(gateway_ed25519_public_key),
        )?;
        verification_methods.push(multikey_gateway_ed25519);
    };

    let avatar = match &profile.avatar {
        Some(image) => {
            // Media is expected to be local (verified on database read)
            let file_info = image.expect_file_info();
            let actor_image = ActorImage {
                object_type: IMAGE.to_string(),
                url: media_server.url_for(&file_info.file_name),
                media_type: file_info.media_type.clone(),
            };
            Some(actor_image)
        },
        None => None,
    };
    let banner = match &profile.banner {
        Some(image) => {
            let file_info = image.expect_file_info();
            let actor_image = ActorImage {
                object_type: IMAGE.to_string(),
                url: media_server.url_for(&file_info.file_name),
                media_type: file_info.media_type.clone(),
            };
            Some(actor_image)
        },
        None => None,
    };
    let mut attachments = vec![];
    for proof in profile.identity_proofs.clone().into_inner() {
        let attachment_value = match proof.proof_type {
            IdentityProofType::LegacyEip191IdentityProof |
                IdentityProofType::LegacyMinisignIdentityProof =>
            {
                // Don't attach legacy identity proofs
                continue;
            },
            _ => proof.value,
        };
        attachments.push(attachment_value);
    };
    for payment_option in profile.payment_options.clone().into_inner() {
        let attachment = attach_payment_option(
            authority,
            profile.id,
            &profile.username,
            payment_option,
        );
        let attachment_value = serde_json::to_value(attachment)
            .expect("attachment should be serializable");
        attachments.push(attachment_value);
    };
    for field in profile.extra_fields.clone().into_inner() {
        let attachment = attach_extra_field(field);
        let attachment_value = serde_json::to_value(attachment)
            .expect("attachment should be serializable");
        attachments.push(attachment_value);
    };
    let mut emojis = vec![];
    for db_emoji in profile.emojis.inner() {
        // TODO: FEP-EF61: portable or anonymous emojis?
        let emoji = build_emoji(server_uri.as_str(), media_server, db_emoji);
        emojis.push(emoji);
    };
    let aliases = profile.aliases.clone().into_actor_ids();
    // HTML representation
    let maybe_profile_url = match authority.root() {
        AuthorityRoot::Server(uri) => {
            let profile_url = local_actor_id(uri.as_str(), &profile.username);
            Some(profile_url)
        },
        // TODO: FEP-EF61: client should use server's URL template
        AuthorityRoot::Key(_) => None,
    };

    let gateways = authority.is_fep_ef61()
        .then_some(vec![server_uri.to_string()])
        .unwrap_or_default();
    let actor = Actor {
        _context: build_actor_context(),
        id: actor_id,
        object_type: actor_data.object_type,
        name: profile.display_name.clone(),
        preferred_username: profile.username.clone(),
        inbox: id_builder.build_string_unchecked(&actor_data.inbox),
        outbox: id_builder.build_string_unchecked(&actor_data.outbox),
        followers: actor_data.followers
            .as_ref()
            .map(|uri| id_builder.build_string_unchecked(uri)),
        following: Some(id_builder.build_string_unchecked(&following)),
        subscribers: actor_data.subscribers
            .as_ref()
            .map(|uri| id_builder.build_string_unchecked(uri)),
        featured: actor_data.featured
            .as_ref()
            .map(|uri| id_builder.build_string_unchecked(uri)),
        affiliations: maybe_affiliations,
        attributed_to: maybe_administrators,
        can_view: account.profile()
            .group_type()
            .map(|group_type| match group_type {
                GroupType::Public => AFFILIATION_NONE,
                GroupType::Private => AFFILIATION_MEMBER,
            }),
        can_create: account.profile()
            .group_type()
            .map(|group_type| match group_type {
                GroupType::Public => AFFILIATION_NONE,
                GroupType::Private => AFFILIATION_MEMBER,
            }),
        assertion_method: verification_methods,
        public_key: maybe_public_key_pem,
        implements: vec![],
        generator: Some(Application::new()),
        icon: avatar,
        image: banner,
        summary: profile.bio.clone(),
        also_known_as: aliases,
        attachment: attachments,
        tag: emojis,
        manually_approves_followers: profile.manually_approves_followers,
        // Some applications don't work properly if this flag is not set
        discoverable: true,
        url: maybe_profile_url,
        published: Some(profile.created_at),
        updated: Some(profile.updated_at),
        gateways: gateways,
    };
    Ok(actor)
}

pub fn build_instance_actor(
    instance: &Instance,
) -> Result<Actor, KeySerializationError> {
    let actor_id = local_instance_actor_id(instance.uri_str());
    let actor_inbox = LocalActorCollection::Inbox.of(&actor_id);
    let actor_outbox = LocalActorCollection::Outbox.of(&actor_id);
    let public_key_pem =
        PublicKeyPem::new_local(&actor_id, &instance.rsa_secret_key)?;
    let verification_methods = vec![
        Multikey::new_rsa_local(&actor_id, &instance.rsa_secret_key)?,
        Multikey::new_ed25519_local(&actor_id, &instance.ed25519_secret_key)?,
    ];
    let actor = Actor {
        _context: build_actor_context(),
        id: actor_id,
        object_type: APPLICATION.to_string(),
        name: Some(instance.webfinger_hostname()),
        preferred_username: instance.webfinger_hostname(),
        inbox: actor_inbox,
        outbox: actor_outbox,
        followers: None,
        following: None,
        subscribers: None,
        featured: None,
        affiliations: None,
        attributed_to: None,
        can_view: None,
        can_create: None,
        assertion_method: verification_methods,
        public_key: Some(public_key_pem),
        implements: Application::new().implements,
        generator: None,
        icon: None,
        image: None,
        summary: None,
        also_known_as: vec![],
        attachment: vec![],
        tag: vec![],
        manually_approves_followers: false,
        discoverable: false,
        url: None,
        published: None,
        updated: None,
        gateways: vec![],
    };
    Ok(actor)
}

#[cfg(test)]
mod tests {
    use apx_sdk::core::url::http_uri::HttpUri;
    use serde_json::json;
    use uuid::uuid;
    use mitra_models::{
        accounts::types::{AutomatedAccountDetailed, UserAccountDetailed},
        profiles::types::DbActorProfile,
    };
    use super::*;

    const INSTANCE_URI: &str = "https://server.example";

    #[test]
    fn test_build_local_actor() {
        let instance_uri = HttpUri::parse(INSTANCE_URI).unwrap();
        let mut profile = DbActorProfile::local_for_test("testuser");
        profile.bio = Some("testbio".to_string());
        profile.created_at = DateTime::parse_from_rfc3339("2023-02-24T23:36:38Z")
            .unwrap()
            .with_timezone(&Utc);
        profile.updated_at = profile.created_at;
        let user = UserAccountDetailed { profile, ..Default::default() };
        let authority = Authority::server(&instance_uri);
        let media_server = MediaServer::for_test(INSTANCE_URI);
        let actor = build_local_actor(
            &authority,
            &media_server,
            &user,
        ).unwrap();
        let value = serde_json::to_value(actor).unwrap();
        let expected_value = json!({
            "@context": [
                "https://www.w3.org/ns/activitystreams",
                "https://www.w3.org/ns/cid/v1",
                "https://w3id.org/security/v1",
                "https://w3id.org/security/data-integrity/v2",
                {
                    "manuallyApprovesFollowers": "as:manuallyApprovesFollowers",
                    "schema": "http://schema.org/",
                    "PropertyValue": "schema:PropertyValue",
                    "value": "schema:value",
                    "toot": "http://joinmastodon.org/ns#",
                    "discoverable": "toot:discoverable",
                    "featured": "toot:featured",
                    "Emoji": "toot:Emoji",
                    "mitra": "http://jsonld.mitra.social#",
                    "subscribers": "mitra:subscribers",
                    "VerifiableIdentityStatement": "mitra:VerifiableIdentityStatement",
                    "MitraJcsEip191Signature2022": "mitra:MitraJcsEip191Signature2022",
                    "gateways": "mitra:gateways",
                    "implements": "mitra:implements",
                    "proofValue": "sec:proofValue",
                    "proofPurpose": "sec:proofPurpose",
                },
            ],
            "id": "https://server.example/users/testuser",
            "type": "Person",
            "preferredUsername": "testuser",
            "inbox": "https://server.example/users/testuser/inbox",
            "outbox": "https://server.example/users/testuser/outbox",
            "followers": "https://server.example/users/testuser/followers",
            "following": "https://server.example/users/testuser/following",
            "subscribers": "https://server.example/users/testuser/subscribers",
            "featured": "https://server.example/users/testuser/collections/featured",
            "assertionMethod": [
                {
                    "id": "https://server.example/users/testuser#main-key",
                    "type": "Multikey",
                    "controller": "https://server.example/users/testuser",
                    "publicKeyMultibase": "zP7FcPGbPmVLQ8rZVXjUxJoZUa6JFcex7spSd7jwApB1jQxQJFLqu7shYhHDMhdVzAV7UZd5x8sPEi7Xk4sHCGRRHJTx16AkxM8NovcN4mq7UNVcAd6fDrLtxDjou7SUVQD39LHG6FbyA4Zkwb1K12crRNcLt18r1TMpwghQAKJt8LCTFxyVEKAxNTjMXLjWC9W",
                },
                {
                    "id": "https://server.example/users/testuser#ed25519-key",
                    "type": "Multikey",
                    "controller": "https://server.example/users/testuser",
                    "publicKeyMultibase": "z6MkvUie7gDQugJmyDQQPhMCCBfKJo7aGvzQYF2BqvFvdwx6",
                },
            ],
            "publicKey": {
                "id": "https://server.example/users/testuser#main-key",
                "owner": "https://server.example/users/testuser",
                "publicKeyPem": "-----BEGIN PUBLIC KEY-----\nMIGfMA0GCSqGSIb3DQEBAQUAA4GNADCBiQKBgQC8GBBfi7EX2ToWtjgSb56IC9tB\nz/454lijFKrEtLfy5DFVJFf3nkmNU/LSFxHQK8yyN9NtByUXA+irLJZ1YWUHlZZ7\nmScvs2Ij4SBv8Ux07MQGKv71kodFkH/0WEPl2TjOtxiq6a9pTIowT77w85YXH0ws\nzYkwnIaymo/uryRnKQIDAQAB\n-----END PUBLIC KEY-----\n",
            },
            "generator": {
                "type": "Application",
                "implements": [
                    {
                        "name": "RFC-9421: HTTP Message Signatures",
                        "href": "https://datatracker.ietf.org/doc/html/rfc9421",
                    },
                    {
                        "name": "RFC-9421 signatures using the Ed25519 algorithm",
                        "href": "https://datatracker.ietf.org/doc/html/rfc9421#name-eddsa-using-curve-edwards25",
                    },
                    {
                        "name": "RFC-9421 signatures using the ml-dsa-44 algorithm",
                        "href": "https://c2sp.org/httpsig-pq@v1.0.0#ml-dsa-44",
                    },
                ],
            },
            "summary": "testbio",
            "manuallyApprovesFollowers": false,
            "discoverable": true,
            "url": "https://server.example/users/testuser",
            "published": "2023-02-24T23:36:38Z",
            "updated": "2023-02-24T23:36:38Z",
        });
        assert_eq!(value, expected_value);
    }

    #[test]
    fn test_build_local_actor_group() {
        let instance_uri = HttpUri::parse(INSTANCE_URI).unwrap();
        let authority = Authority::server(&instance_uri);
        let media_server = MediaServer::for_test(INSTANCE_URI);
        let account = AutomatedAccountDetailed::group_for_test();
        let actor = build_local_actor(
            &authority,
            &media_server,
            &account,
        ).unwrap();
        assert_eq!(actor.object_type, GROUP);
        assert_eq!(
            actor.affiliations.unwrap().to_string(),
            format!(
                "https://server.example/ap/actors/{}/affiliations",
                account.id,
            ),
        );
        assert_eq!(
            actor.attributed_to.unwrap().to_string(),
            format!(
                "https://server.example/ap/actors/{}/administrators",
                account.id,
            ),
        );
    }

    #[test]
    fn test_build_local_actor_fep_ef61() {
        let instance_uri = HttpUri::parse(INSTANCE_URI).unwrap();
        let mut profile = DbActorProfile::local_for_test("testuser");
        profile.id = uuid!("11fa64ff-b5a3-47bf-b23d-22b360581c3f");
        profile.bio = Some("testbio".to_string());
        profile.created_at = DateTime::parse_from_rfc3339("2023-02-24T23:36:38Z")
            .unwrap()
            .with_timezone(&Utc);
        profile.updated_at = profile.created_at;
        let user = UserAccountDetailed::for_test(profile);
        let authority = Authority::key_with_gateway(
            &user.ed25519_secret_key,
            &instance_uri,
        );
        let media_server = MediaServer::for_test(INSTANCE_URI);
        let actor = build_local_actor(
            &authority,
            &media_server,
            &user,
        ).unwrap();
        let value = serde_json::to_value(actor).unwrap();
        let expected_value = json!({
            "@context": [
                "https://www.w3.org/ns/activitystreams",
                "https://www.w3.org/ns/cid/v1",
                "https://w3id.org/security/v1",
                "https://w3id.org/security/data-integrity/v2",
                {
                    "manuallyApprovesFollowers": "as:manuallyApprovesFollowers",
                    "schema": "http://schema.org/",
                    "PropertyValue": "schema:PropertyValue",
                    "value": "schema:value",
                    "toot": "http://joinmastodon.org/ns#",
                    "discoverable": "toot:discoverable",
                    "featured": "toot:featured",
                    "Emoji": "toot:Emoji",
                    "mitra": "http://jsonld.mitra.social#",
                    "subscribers": "mitra:subscribers",
                    "VerifiableIdentityStatement": "mitra:VerifiableIdentityStatement",
                    "MitraJcsEip191Signature2022": "mitra:MitraJcsEip191Signature2022",
                    "gateways": "mitra:gateways",
                    "implements": "mitra:implements",
                    "proofValue": "sec:proofValue",
                    "proofPurpose": "sec:proofPurpose",
                },
            ],
            "id": "https://server.example/.well-known/apgateway/did:key:z6MkvUie7gDQugJmyDQQPhMCCBfKJo7aGvzQYF2BqvFvdwx6/actors/11fa64ff-b5a3-47bf-b23d-22b360581c3f",
            "type": "Person",
            "preferredUsername": "testuser",
            "inbox": "https://server.example/.well-known/apgateway/did:key:z6MkvUie7gDQugJmyDQQPhMCCBfKJo7aGvzQYF2BqvFvdwx6/actors/11fa64ff-b5a3-47bf-b23d-22b360581c3f/inbox",
            "outbox": "https://server.example/.well-known/apgateway/did:key:z6MkvUie7gDQugJmyDQQPhMCCBfKJo7aGvzQYF2BqvFvdwx6/actors/11fa64ff-b5a3-47bf-b23d-22b360581c3f/outbox",
            "followers": "https://server.example/.well-known/apgateway/did:key:z6MkvUie7gDQugJmyDQQPhMCCBfKJo7aGvzQYF2BqvFvdwx6/actors/11fa64ff-b5a3-47bf-b23d-22b360581c3f/followers",
            "following": "https://server.example/.well-known/apgateway/did:key:z6MkvUie7gDQugJmyDQQPhMCCBfKJo7aGvzQYF2BqvFvdwx6/actors/11fa64ff-b5a3-47bf-b23d-22b360581c3f/following",
            "subscribers": "https://server.example/.well-known/apgateway/did:key:z6MkvUie7gDQugJmyDQQPhMCCBfKJo7aGvzQYF2BqvFvdwx6/actors/11fa64ff-b5a3-47bf-b23d-22b360581c3f/subscribers",
            "featured": "https://server.example/.well-known/apgateway/did:key:z6MkvUie7gDQugJmyDQQPhMCCBfKJo7aGvzQYF2BqvFvdwx6/actors/11fa64ff-b5a3-47bf-b23d-22b360581c3f/collections/featured",
            "assertionMethod": [
                {
                    "id": "https://server.example/.well-known/apgateway/did:key:z6MkvUie7gDQugJmyDQQPhMCCBfKJo7aGvzQYF2BqvFvdwx6/actors/11fa64ff-b5a3-47bf-b23d-22b360581c3f#main-key",
                    "type": "Multikey",
                    "controller": "https://server.example/.well-known/apgateway/did:key:z6MkvUie7gDQugJmyDQQPhMCCBfKJo7aGvzQYF2BqvFvdwx6/actors/11fa64ff-b5a3-47bf-b23d-22b360581c3f",
                    "publicKeyMultibase": "zP7FcPGbPmVLQ8rZVXjUxJoZUa6JFcex7spSd7jwApB1jQxQJFLqu7shYhHDMhdVzAV7UZd5x8sPEi7Xk4sHCGRRHJTx16AkxM8NovcN4mq7UNVcAd6fDrLtxDjou7SUVQD39LHG6FbyA4Zkwb1K12crRNcLt18r1TMpwghQAKJt8LCTFxyVEKAxNTjMXLjWC9W",
                },
                {
                    "id": "https://server.example/.well-known/apgateway/did:key:z6MkvUie7gDQugJmyDQQPhMCCBfKJo7aGvzQYF2BqvFvdwx6/actors/11fa64ff-b5a3-47bf-b23d-22b360581c3f#ed25519-key",
                    "type": "Multikey",
                    "controller": "https://server.example/.well-known/apgateway/did:key:z6MkvUie7gDQugJmyDQQPhMCCBfKJo7aGvzQYF2BqvFvdwx6/actors/11fa64ff-b5a3-47bf-b23d-22b360581c3f",
                    "publicKeyMultibase": "z6MkvUie7gDQugJmyDQQPhMCCBfKJo7aGvzQYF2BqvFvdwx6",
                },
            ],
            "publicKey": {
                "id": "https://server.example/.well-known/apgateway/did:key:z6MkvUie7gDQugJmyDQQPhMCCBfKJo7aGvzQYF2BqvFvdwx6/actors/11fa64ff-b5a3-47bf-b23d-22b360581c3f#main-key",
                "owner": "https://server.example/.well-known/apgateway/did:key:z6MkvUie7gDQugJmyDQQPhMCCBfKJo7aGvzQYF2BqvFvdwx6/actors/11fa64ff-b5a3-47bf-b23d-22b360581c3f",
                "publicKeyPem": "-----BEGIN PUBLIC KEY-----\nMIGfMA0GCSqGSIb3DQEBAQUAA4GNADCBiQKBgQC8GBBfi7EX2ToWtjgSb56IC9tB\nz/454lijFKrEtLfy5DFVJFf3nkmNU/LSFxHQK8yyN9NtByUXA+irLJZ1YWUHlZZ7\nmScvs2Ij4SBv8Ux07MQGKv71kodFkH/0WEPl2TjOtxiq6a9pTIowT77w85YXH0ws\nzYkwnIaymo/uryRnKQIDAQAB\n-----END PUBLIC KEY-----\n",
            },
            "generator": {
                "type": "Application",
                "implements": [
                    {
                        "name": "RFC-9421: HTTP Message Signatures",
                        "href": "https://datatracker.ietf.org/doc/html/rfc9421",
                    },
                    {
                        "name": "RFC-9421 signatures using the Ed25519 algorithm",
                        "href": "https://datatracker.ietf.org/doc/html/rfc9421#name-eddsa-using-curve-edwards25",
                    },
                    {
                        "name": "RFC-9421 signatures using the ml-dsa-44 algorithm",
                        "href": "https://c2sp.org/httpsig-pq@v1.0.0#ml-dsa-44",
                    },
                ],
            },
            "summary": "testbio",
            "manuallyApprovesFollowers": false,
            "discoverable": true,
            "published": "2023-02-24T23:36:38Z",
            "updated": "2023-02-24T23:36:38Z",
            "gateways": [
                "https://server.example"
            ],
        });
        assert_eq!(value, expected_value);
    }

    #[test]
    fn test_build_instance_actor() {
        let instance_uri = "https://server.example/";
        let instance = Instance::for_test(instance_uri);
        let actor = build_instance_actor(&instance).unwrap();
        let value = serde_json::to_value(actor).unwrap();
        let expected_value = json!({
            "@context": [
                "https://www.w3.org/ns/activitystreams",
                "https://www.w3.org/ns/cid/v1",
                "https://w3id.org/security/v1",
                "https://w3id.org/security/data-integrity/v2",
                {
                    "manuallyApprovesFollowers": "as:manuallyApprovesFollowers",
                    "schema": "http://schema.org/",
                    "PropertyValue": "schema:PropertyValue",
                    "value": "schema:value",
                    "toot": "http://joinmastodon.org/ns#",
                    "discoverable": "toot:discoverable",
                    "featured": "toot:featured",
                    "Emoji": "toot:Emoji",
                    "mitra": "http://jsonld.mitra.social#",
                    "subscribers": "mitra:subscribers",
                    "VerifiableIdentityStatement": "mitra:VerifiableIdentityStatement",
                    "MitraJcsEip191Signature2022": "mitra:MitraJcsEip191Signature2022",
                    "gateways": "mitra:gateways",
                    "implements": "mitra:implements",
                    "proofValue": "sec:proofValue",
                    "proofPurpose": "sec:proofPurpose",
                },
            ],
            "id": "https://server.example/actor",
            "type": "Application",
            "name": "server.example",
            "preferredUsername": "server.example",
            "inbox": "https://server.example/actor/inbox",
            "outbox": "https://server.example/actor/outbox",
            "assertionMethod": [
                {
                    "id": "https://server.example/actor#main-key",
                    "type": "Multikey",
                    "controller": "https://server.example/actor",
                    "publicKeyMultibase": "zP7FcPGbPmVLQ8rZVXjUxJoZUa6JFcex7spSd7jwApB1jQxQJFLqu7shYhHDMhdVzAV7UZd5x8sPEi7Xk4sHCGRRHJTx16AkxM8NovcN4mq7UNVcAd6fDrLtxDjou7SUVQD39LHG6FbyA4Zkwb1K12crRNcLt18r1TMpwghQAKJt8LCTFxyVEKAxNTjMXLjWC9W",
                },
                {
                    "id": "https://server.example/actor#ed25519-key",
                    "type": "Multikey",
                    "controller": "https://server.example/actor",
                    "publicKeyMultibase": "z6MkvUie7gDQugJmyDQQPhMCCBfKJo7aGvzQYF2BqvFvdwx6",
                },
            ],
            "publicKey": {
                "id": "https://server.example/actor#main-key",
                "owner": "https://server.example/actor",
                "publicKeyPem": "-----BEGIN PUBLIC KEY-----\nMIGfMA0GCSqGSIb3DQEBAQUAA4GNADCBiQKBgQC8GBBfi7EX2ToWtjgSb56IC9tB\nz/454lijFKrEtLfy5DFVJFf3nkmNU/LSFxHQK8yyN9NtByUXA+irLJZ1YWUHlZZ7\nmScvs2Ij4SBv8Ux07MQGKv71kodFkH/0WEPl2TjOtxiq6a9pTIowT77w85YXH0ws\nzYkwnIaymo/uryRnKQIDAQAB\n-----END PUBLIC KEY-----\n",
            },
            "implements": [
                {
                    "name": "RFC-9421: HTTP Message Signatures",
                    "href": "https://datatracker.ietf.org/doc/html/rfc9421",
                },
                {
                    "name": "RFC-9421 signatures using the Ed25519 algorithm",
                    "href": "https://datatracker.ietf.org/doc/html/rfc9421#name-eddsa-using-curve-edwards25",
                },
                {
                    "name": "RFC-9421 signatures using the ml-dsa-44 algorithm",
                    "href": "https://c2sp.org/httpsig-pq@v1.0.0#ml-dsa-44",
                },
            ],
            "manuallyApprovesFollowers": false,
            "discoverable": false,
        });
        assert_eq!(value, expected_value);
    }
}
