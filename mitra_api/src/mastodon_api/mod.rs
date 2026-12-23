use actix_multipart::form::MultipartFormConfig;
use actix_web::{
    body::{BodySize, BoxBody, EitherBody, MessageBody},
    dev::{ServiceFactory, ServiceRequest, ServiceResponse},
    error::ResponseError,
    http::StatusCode,
    middleware::{
        ErrorHandlerResponse,
        ErrorHandlers,
    },
    web,
    Error,
    HttpRequest,
    Scope,
};
use log::Level;
use serde_qs::{
    actix::QsQueryConfig,
    Config as QsConfig,
};

use crate::{
    http::log_response_error,
    ratelimit::RatelimitConfigs,
};

pub mod accounts;
mod admin;
pub mod apps;
mod bookmarks;
mod conversations;
mod custom_emojis;
pub mod directory;
mod favourites;
mod filters;
pub mod follow_requests;
pub mod groups;
pub mod instance;
pub mod lists;
pub mod markers;
mod media;
mod media_proxy;
mod mutes;
pub mod notifications;
pub mod oauth;
mod polls;
mod preferences;
mod reactions;
pub mod search;
mod settings;
pub mod statuses;
mod subscriptions;
pub mod timelines;

pub mod auth;
pub mod errors;
pub mod media_server;
mod microsyntax;
mod pagination;
mod serializers;
mod uploads;

const MASTODON_API_VERSION: &str = "4.0.0";

use errors::{MastodonError, MastodonErrorData};
pub use oauth::views::oauth_api_scope;

fn validation_error_handler(
    error: impl ResponseError,
    _: &HttpRequest,
) -> Error {
    MastodonError::ValidationError(error.to_string()).into()
}

/// Error handler for 401 Unauthorized
fn create_error_handlers() -> ErrorHandlers<BoxBody> {
    // Creates and returns actix middleware
    ErrorHandlers::new()
        .default_handler_client(|response| {
            log_response_error(Level::Info, &response);
            Ok(ErrorHandlerResponse::Response(response.map_into_left_body()))
        })
        .handler(StatusCode::UNAUTHORIZED, |response| {
            let response_new = response.map_body(|_, body: BoxBody| {
                if let BodySize::None | BodySize::Sized(0) = body.size() {
                    // Insert error description if response body is empty
                    // https://github.com/actix/actix-extras/issues/156
                    let error_data =
                        MastodonErrorData::new("auth header is not present");
                    let error_data = serde_json::to_string(&error_data)
                        .expect("object should be serializable");
                    BoxBody::new(error_data)
                } else {
                    body.boxed()
                }
            });
            log_response_error(Level::Info, &response_new);
            Ok(ErrorHandlerResponse::Response(response_new.map_into_right_body()))
        })
}

pub fn mastodon_qs_config() -> QsConfig {
    QsConfig::new().use_form_encoding(true).max_depth(2)
}

pub fn mastodon_api_scope(
    payload_size_limit: usize,
    ratelimit_configs: RatelimitConfigs,
) -> Scope<impl ServiceFactory<
    ServiceRequest,
    Config = (),
    Response = ServiceResponse<EitherBody<BoxBody>>,
    Error = Error,
    InitError = (),
>> {
    let path_config = web::PathConfig::default()
        .error_handler(validation_error_handler);
    let query_config = web::QueryConfig::default()
        .error_handler(validation_error_handler);
    let json_config = web::JsonConfig::default()
        .limit(payload_size_limit)
        .error_handler(validation_error_handler);
    let form_config = web::FormConfig::default()
        .error_handler(validation_error_handler);
    let multipart_form_config = MultipartFormConfig::default()
        .total_limit(payload_size_limit)
        .memory_limit(payload_size_limit)
        .error_handler(validation_error_handler);
    let multiquery_config = QsQueryConfig::default()
        .qs_config(mastodon_qs_config())
        .error_handler(validation_error_handler);
    web::scope("/api")
        .app_data(path_config)
        .app_data(query_config)
        .app_data(json_config)
        .app_data(form_config)
        .app_data(multipart_form_config)
        .app_data(multiquery_config)
        .wrap(create_error_handlers())
        .service(accounts::views::account_api_scope(ratelimit_configs))
        .service(admin::posts::views::admin_post_api_scope())
        .service(admin::accounts::views::admin_account_api_v1_scope())
        .service(admin::accounts::views::admin_account_api_v2_scope())
        .service(apps::views::application_api_scope())
        .service(bookmarks::views::bookmark_api_scope())
        .service(conversations::views::conversation_api_scope())
        .service(custom_emojis::views::custom_emoji_api_scope())
        .service(directory::views::directory_api_scope())
        .service(favourites::views::favourite_api_scope())
        .service(filters::views::filter_api_scope())
        .service(follow_requests::views::follow_request_api_scope())
        .service(groups::views::group_api_scope())
        .service(instance::views::instance_api_v1_scope())
        .service(instance::views::instance_api_v2_scope())
        .service(lists::views::list_api_scope())
        .service(markers::views::marker_api_scope())
        .service(media::views::media_api_v1_scope())
        .service(media::views::media_api_v2_scope())
        .service(media_proxy::views::media_proxy_scope())
        .service(mutes::views::mute_api_scope())
        .service(notifications::views::notification_api_v1_scope())
        .service(notifications::views::notification_api_v2_scope())
        .service(notifications::views::notification_api_pleroma_v1_scope())
        .service(polls::views::poll_api_scope())
        .service(preferences::views::preferences_api_scope())
        .service(reactions::views::reaction_api_scope())
        .service(search::views::search_api_scope())
        .service(settings::views::settings_api_scope())
        .service(statuses::views::status_api_scope())
        .service(subscriptions::views::subscription_api_scope())
        .service(timelines::views::timeline_api_scope())
}

#[cfg(test)]
mod tests {
    use serde::Deserialize;
    use super::*;

    #[test]
    fn test_serde_qs_config() {
        #[derive(Deserialize)]
        struct Data {
            ids: Vec<String>,
        }

        let config = mastodon_qs_config();

        let value = "ids[]=a&ids[]=b";
        let data = config.deserialize_str::<Data>(value).unwrap();
        assert_eq!(data.ids, vec!["a", "b"]);

        let value = "ids%5B%5D=a&ids%5B%5D=b";
        let data = config.deserialize_str::<Data>(value).unwrap();
        assert_eq!(data.ids, vec!["a", "b"]);

        let value = "ids=a&ids=b";
        let data = config.deserialize_str::<Data>(value).unwrap();
        assert_eq!(data.ids, vec!["a", "b"]);
    }
}
