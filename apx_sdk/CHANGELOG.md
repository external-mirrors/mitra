# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/).

## [Unreleased]

### Added

- Added support for multikeys encoded using `base-64-url-no-pad` alphabet.
- Added `verify_json_signature` function.
- Added `mldsa-44-pub` and `mldsa-44-priv` multicodecs.
- Added `crypto::ml_dsa` module containing functions for working with ML-DSA keys and signatures.
- Added support for verification of ML-DSA-44 HTTP signatures.
- Added support for verification of ML-DSA-44 integrity proofs.

### Changed

- Changed MSRV to 1.89.
- Changed license from AGPL-3.0 to MIT.
- Stop requiring `hex` dependency if `eip191` feature is not enabled.
- Updated `rsa`, `ed25519-dalek`, `k256` and `rand` dependencies.
- Increased the size of the key produced by `generate_weak_rsa_key` to 1024 bits.
- Raised minimum `serde_json` version to 1.0.157.
- **Breaking:** Return `KeySerializationError::Pem` when key of unsupported type is passed to `PublicKey::from_pem`.
- **Breaking:** Return `JsonSignatureVerificationError::UnsupportedProofType` when cryptosuite is not supported.
- Allowed `proofValue` to be encoded using `base-64-url-no-pad` alphabet.

### Fixed

- Changed allowed number of redirects in `fetch_object` to 3.
- Return error if `did:key` encodes secret key or hash.

## [0.28.0] - 2026-11-03

### Added

- Added `deserialize_into_object_id_typed` function.
- Added `decode_urlsafe_no_pad` function to `base64` module.
- Added `to_canonical()` method to `NonCanonicalUri` type.
- Implemented `Serialize` and `Deserialize` for `CanonicalUri` type.

### Changed

- Updated `reqwest` to version 0.13.
- Added `rustls-tls-no-provider` feature. Default TLS backend (`rustls-tls`) now requires `aws-lc-rs`.

### Removed

- Removed `encode_multibase_base58btc` and `decode_multibase_base58btc` functions.
- Removed `parse_url` function from `url::canonical` module.
- Removed `CanonicalUri::to_http_uri` method.

### Security

- Include query in `(request-target)` value when creating/verifying Cavage HTTP signatures.
- Require signed `Date`, `(created)` and `(expires)` components when verifying Cavage HTTP signatures.

## [0.27.0] - 2026-08-29

### Added

- Implemented `Deserialize` for `NonCanonicalUri` type.
- Added `origin()` method to `NonCanonicalUri` type.
- Added `gateways()` method to `ApUri` type.
- Added `OpaqueDid` type.
- Added `to_opaque_did()` method to `Did` type.

### Changed

- Renamed `MultibaseError::UnknownBase` to `UnexpectedBase`.
- Changed return error type in `PublicKey::from_multikey` and `PublicKey::from_pem` methods to `KeySerializationError`.
- Allowed all DID methods in DID URLs and 'ap' URIs.

### Deprecated

- Deprecated `CanonicalUri::to_http_uri` function.

### Removed

- Removed incorrect implementation of `Deserialize` for `CanonicalUri`.
- Removed `UriString` re-export from `url::common` module.

### Fixed

- Fixed parsing of `ap+ef61` URIs into `CanonicalUri` and `NonCanonicalUri`.

## [0.26.0] - 2026-07-02

### Added

- Added `NonCanonicalUri` type to `url::canonical` module.
- Accept 'ap' URIs with `ap+ef61` scheme.
- Added `Multibase` type to `multibase` module.
- Implemented `base64-url-no-pad` multibase encoding.
- Parse `expires` attribute of integrity proof.

### Changed

- Changed MSRV to 1.85.0.
- Changed Rust edition to 2024.
- Added `Base64Error` variant to `MultibaseError` enum and renamed `DecodeError` to `Base58Error`.

### Deprecated

- Deprecated `parse_url` function.
- Deprecated `decode_multibase_base58btc` and `encode_multibase_base58btc` functions.

### Security

- Block requests to shared and benchmarking IP addresses.

## [0.25.0] - 2026-05-30

### Added

- Re-exported `Host` from `http_url_whatwg` module.
- Added `no_proxy` parameter to `FederationAgent`.
- Implemented `Debug` and `PartialEq` for `PublicKey` type.
- Added `to_multikey` and `to_pem` methods to `PublicKey` type.

### Changed

- Changed MSRV to 1.81.0.
- Migrated to `thiserror` 2.0.
- Replaced `required_components` argument in `parse_http_signature_rfc9421` with a boolean flag.
- Don't try to extract content digest if request method is not POST, PUT or PATCH.
- Changed return type of `get_hostname` to `Host<String>`.

### Security

- Return `NoDigest` error if digest header is not present in POST, PUT or PATCH request.
- Require signed digest header if request method is POST, PUT or PATCH.

## [0.24.0] - 2026-05-13

### Added

- Added `authority` field to `HttpSignatureData` struct.
- Added `verify_fetched_object` function.
- Added `resource_uri` method to `WebfingerAddress`.

### Changed

- Extract authority from request URI when processing `@authority` RFC-9421 component.
- Do not perform authentication in `fetch_object` function.
- Do not extract fragment in `fetch_object` function.

### Removed

- Removed `query` parameter from `fetch_json` function.

### Security

- Harden SSRF protection by treating link-local and unspecified addresses as unsafe.
- Block requests to mapped IPv4 private addresses.

## [0.23.0] - 2026-05-05

### Added

- Added documentation to `apx_sdk::addresses` module.
- Implemented `Hash` for `WebfingerAddress`.
- Added `actor_id` method to `JsonResourceDescriptor` type.
- Added `is_subdomain_of` function to `hostname` module.
- Implemented `Debug` for `CanonicalUri` type.

### Changed

- Renamed `WebfingerAddress::acct` to `short_address`.
- Renamed `find_actor_id` method on `JsonResourceDescriptor` to `actor_id_for_type`.
- Add `alg` parameter to RFC-9421 signatures.

### Fixed

- Authenticate fetched object before extracting fragment.

## [0.22.0] - 2026-03-27

### Added

- Added `ed25519_public_key_to_pkcs8_pem` function.

### Changed

- Add response URL to `FetchError::JsonParseError`.
- Don't strip query parameters when converting key ID to actor ID.
- Return detailed error when decoding Ed25519 key from PEM.
- Improved error message when signed header has invalid value.
- Changed MSRV to 1.77.0.

### Deprecated

- Marked `verify_rsa_json_signature` as deprecated.

## [0.21.0] - 2026-01-27

### Added

- Support `wasm32-unknown-unknown` compilation target in `apx_sdk`.
- Added `scheme()` and `base()` methods to `ApUri` type.
- Added support for `ap` URIs to `parse_object_id` function.

### Fixed

- Bumped `rsa` dependency version to remove compilation warning.
- Fixed JSON signature generation on `wasm32-unknown-unknown` target.
- Fixed compilation warning in `ecdsa` module.

## [0.20.0] - 2025-11-05

### Added

- Added `verification_method_id` method to `DidPkh` type.
- Added support for `@request-target` RFC-9421 derived component.
- Added `without_query` method to `ApUri` type.
- Added `is_same_uri` function to `url::canonical` module.
- Added `ownership` module to `apx_sdk` package.
- Implement `Copy` and `Debug` for `CoreType` type.

### Changed

- Hide `ProofType::JcsEip191Signature` variant if `eip191` feature flag is not enabled.
- Hide `ProofType::JcsBlake2Ed25519Signature` variant if `minisign` feature flag is not enabled.
- Add component ID to RFC-9421 "unsupported component" error message.
- Return error if 'ap' URI with percent-encoded DID is passed to `CanonicalUri::parse_canonical`.
- Strip query parameters when canonicalizing 'ap' URIs.
- Treat public keys and verification methods as different types in `get_core_type`.
- Renamed `is_verification_method` function to `is_key_like`.
- Changed priority of `Actor` to highest in `get_core_type`.
- Allow `properties` with value `null` in JRD links.
- Converted `Origin` struct to enum.

### Deprecated

- Marked `ProofType::JcsRsaSignature` and `ProofType::JcsEddsaSignature` variants as deprecated.

### Fixed

- Use correct verification method ID when creating EIP-191 and minisign-prehashed integrity proofs.

## [0.19.0] - 2025-10-15

### Changed

- Renamed `CanonicalUrl` type to `CanonicalUri`.
- Renamed `ApUrl` type to `ApUri`.
- Renamed `is_ap_url` function to `is_ap_uri`.
- Renamed `HttpUrl` type to `HttpUri`.
- Renamed `VerificationMethod::ApUrl` variant to `VerificationMethod::ApUri`.
- Renamed `VerificationMethod::HttpUrl` variant to `VerificationMethod::HttpUri`.
- Moved `ap_url` module to `url` module as `ap_uri`.
- Moved `http_url` module to `url` module as `http_uri`.
- Moved `http_url_whatwg` module to `url` module.
- Moved `crypto_ecdsa` module to `crypto` module as `ecdsa`.
- Moved `crypto_eddsa` module to `crypto` module as `eddsa`.
- Moved `crypto_rsa` module to `crypto` module as `rsa`.
- Moved `hashes` module to `crypto` module.

## [0.18.0] - 2025-10-08

### Added

- Make `HttpUrl::scheme` method public.
- Support sending requests containing RFC-9421 signatures.
- Support verification of signed requests with all HTTP methods.
- Added `delete_media` method to `deliver` module.

### Changed

- Removed restriction on maximum version of `reqwest` dependency.
- Changed error message in case of invalid `verificationMethod`.
- Changed internal value of `HttpSignatureError::UrlError` to string.
- Allow URLs in `create_http_signature_rfc9421`.
- Always add digest header during signing if request body is provided.
- Don't require POST request to have digest header unless the header is signed.
- Renamed `send_media` to `upload_media`.

### Fixed

- Fixed incorrect error messages in `HttpUrl::parse`.
- Copy port number from URL to `Host` header when creating HTTP signature.

### Security

- Prefer to read content digest from a signed header.

## [0.17.0] - 2025-09-16

### Added

- Added detailed error description to `FetchError::InvalidProof` variant.
- Added `send_media` function.
- Added `decode_sha256_multihash` function.
- Added `Hashlink` type.

### Changed

- Changed MSRV to 1.75.0.
- Renamed `fetch_file` to `fetch_media`.
- Renamed `fetch_file_streaming` to `stream_media`.
- Improved descriptions of request errors.
- Changed object argument type in `send_object` function to `serde_json::Value`.
- Renamed `sha256_multibase` function to `encode_sha256_multihash` and moved it to `multihash` module.
- Changed argument type to `[u8; 32]` in `encode_sha256_multihash`.

### Removed

- Removed `expected_media_type` argument from `fetch_media`.
- Removed `JsonSignatureError` variant from `DelivererError`.

## [0.16.0] - 2025-08-14

### Added

- Support `wasm32-unknown-unknown` compilation target in `apx_core`.
- Added `create_http_signature_rfc9421` function.

### Changed

- Improved documentation of `http_signatures` module.

## [0.15.0] - 2025-08-02

### Added

- Added `is_rfc9421` field to `HttpSignatureData` struct.
- Added `parse` method to `WebfingerAddress` type.
- Added support for `@query` RFC-9421 component.
- Added `fetch_file_streaming` function.

### Security

- Require HTTP signatures to cover request method and target URI.

## [0.14.1] - 2025-06-08

### Changed

- Updated documentation.

### Fixed

- Hide `caip2` and `caip19` modules behind `caip` feature.

## [0.14.0] - 2025-06-08

### Added

- Support SHA-512 content digests.
- Support verification of signed requests with `Content-Digest` header.
- Added `NoDigest` variant to `HttpSignatureVerificationError` enum.
- Support verification of RFC-9421 signatures.
- Made `is_ipv6_hostname` function public in `core::url::hostname`.

### Changed

- Return error if hostname passed to `encode_hostname` contains invalid characters.
- Renamed `create_http_signature` to `create_http_signature_cavage`.
- Renamed `parse_http_signature` to `parse_http_signature_cavage`.
- Return decoded signature string from `parse_http_signature`.
- Renamed `HttpSignatureData.message` field to `base`.
- Add header name to `HttpSignatureVerificationError::HeaderError` messages.
- Renamed `apx_core::urls` module to `http_url_whatwg`.
- Disabled optional crate features by default (`caip`, `didpkh`, `eip191`, `minisign`).

### Removed

- Removed `normalize_origin` function.

### Fixed

- Return `http` when using `guess_protocol` on an IPv6 hostname.
- Fix incorrect URI scheme returned by `WebfingerAddress::endpoint_uri` when hostname is IPv6 address.

## [0.13.0] - 2025-05-27

### Added

- Added `VerificationMethod` to `CoreType` enum.
- Added `is_verification_method` function.
- Implemented `PartialEq` for `Hostname` type.
- Added `parse_canonical` method to `Url` type.
- Added `is_onion` and `is_i2p` methods to `apx_core::url::hostname` module.
- Support WebFinger addresses with IPv6 hostnames.
- Implemented `Deserialize` for `HttpUrl` type.
- Added `from_pem` method to `PublicKey` type.
- Re-export `VerificationMethod` in `http_signatures::verify`.
- Implemented `Debug` for `ApUrl` type.
- Added `ApUrl` variant to `VerificationMethod` enum.
- Added `without_fragment` method to `ApUrl` type.
- Added `endpoint_uri` method to `WebfingerAddress` type.
- Add `Accept` header when making a request with `fetch_json`.

### Changed

- Moved `Url` type from `apx_sdk` to `apx_core` package.
- Return `ApUrl` from `verify_portable_object`.
- Update `HttpUrl::hostname` and `get_hostname` to return IPv6 addresses with square brackets.
- Renamed `Url` type to `CanonicalUrl`.

### Removed

- Removed `FromStr` implementation from `Url` type.

## [0.12.0] - 2025-04-24

### Added

- Implemented `PartialEq` on `apx_core::ap_url::ApUrl`.
- Implemented `PartialEq` on `apx_sdk::url::Url`.
- Added support for fragment resolution to `fetch_object`.
- Added `DidUrl` type.
- Implemented `parse` method on `VerificationMethod`.
- Implemented `origin` method on `VerificationMethod`.
- Implemented `Display` on `VerificationMethod`.
- Support verification of HTTP signatures created by DID authorities.
- Added `from_multikey` method to `PublicKey` type.

### Changed

- Return `Response` from `send_object` instead of `Option<Response>`.
- Allow choosing backend for `idna`.
- Improved documentation.
- Keep full `DidUrl` when creating `VerificationMethod::DidUrl` enum variant.

### Removed

- Dropped support for `mitra-jcs-rsa-2022` cryptosuite.
- Removed `Did::parse_url` method.

## [0.11.0] - 2025-03-19

### Added

- Added `is_same_http_origin` function.

### Changed

- Allow using `eddsa-jcs-2022` cryptosuite without context injection.
- Added `partOf`, `last`, `next`, `prev` and `current` to the list of collection indicators.

### Fixed

- Fixed validation of portable object fetched from trusted origin.

## [0.10.0] - 2025-03-15

### Added

- Make `with_gateway` function public.
- Added `fep_ef61_trusted_origins` option for `fetch_object`.

### Changed

- Make `get_core_type` return `Collection` if `first` property is present.
- Disallow uppercase letters in HTTP URL host component.
- Compare origins instead of hostnames when verifying fetched non-portable object.
- Moved `encode_hostname` and `guess_protocol` functions to `apx_core::url::hostname` module.

### Removed

- Removed `allow_fep_ef61_noproof` option for `fetch_object`.
- Removed `is_same_hostname` function.

## [0.9.0] - 2025-02-26

### Added

- Support EdDSA HTTP signatures.
- Make `CoreType` and `get_core_type` public.

### Changed

- Include URL in unsafe URL error message.
- Moved `RequestSigner` from `apx_sdk::agent` to `apx_core::http_signatures`.
- Change priority of `Link` in `get_core_type` classifier.
- Renamed `get_object_id` function to `object_to_id`.

### Fixed

- Fixed redirection error when `Location` is a relative URL.

## [0.8.0] - 2025-02-01

### Added

- Added `verification_method_id` method to `DidKey` type.
- Added `sign_object` function.
- Added example of FEP-ae97 server.

### Changed

- Change text representation of deliverer HTTP error to "HTTP error {code}".
- Make `is_actor`, `is_activity`, `is_collection` and `is_object` compatible with FEP-2277.
- Renamed `JsonSigner` type to `VerificationMethod`.
- Renamed `signer` field on `JsonSignatureData` type to `verification_method`.
- Changed type of `message` argument in `create_rsa_sha256_signature` to `&[u8]`.
- Changed return type of `verify_rsa_sha256_signature` to `Result`.
- Changed type of `signature` argument in `verify_eddsa_signature` to `&[u8]`.
- Removed `log` package from dependencies.

## Deprecated

- Marked `sign_object_rsa` as deprecated.

## [0.7.0] - 2024-12-19

### Added

- Implement `Default` for `FederationAgent`.
- Added `remove_quotes` function to `core::http_utils` module.

### Changed

- Make `send_object` return response status and body.
- Make `user_agent` parameter optional in `FederationAgent`.
- Replace `signer_key` and `signer_key_id` fields on `FederationAgent` with `signer` field.
- Make `signer` parameter optional in `FederationAgent`.
- Support media type expression where `profile` parameter is not quoted.

### Removed

- Removed `deliverer_log_response_length` field from `FederationAgent`.
- Removed `is_instance_private` field from `FederationAgent`.

## [0.6.0] - 2024-12-05

### Added

- Added adapters for http version 0.2 types.
- Added `sha256` function to `apx_core::hashes` module.
- Added `sha256_multibase` function to `apx_core::hashes` module.
- Added `deserialize_into_link_href` to `apx_sdk::deserialization` module.

### Changed

- Changed MSRV to 1.66.1.
- Re-export `http` types from `http_types` module.
- Migrated to http package version 1.1.0.
- Migrated to reqwest version 0.12 and rustls version 0.22.
- Use `ContentDigest` type during HTTP signature verification.
- Don't return file size from `fetch_file`.
- Enable HTTP/2 when rustls is used.

## [0.5.0] - 2024-11-20

### Added

- Implement `Debug` and `PartialEq` for `HttpUrl`.
- Added `as_str()` method to `HttpUrl` type.
- Added `origin()` method to `Url` type.
- Implement `Deserialize` for `Url` type.
- Export `iri_string::UriString` as `apx_core::url::common::Uri`.

### Changed

- Rename `JsonSigner` enum variants to `HttpUrl` and `DidUrl`.
- Parse HTTP verification method as `HttpUrl` when verifying JSON signature.
- Parse `keyId` HTTP signature parameter as `HttpUrl`.
- Don't log inbox response if status is not 2xxx.

## [0.4.0] - 2024-11-07

### Added

- Added `skip_verification` parameter to `fetch_object` options.

### Changed

- Make `fetch_object` return `JsonValue`.
- Make `fetch_json` return `JsonValue`.
- Pass `FetchObjectOptions` type to `fetch_object`.

## [0.3.0] - 2024-10-16

### Added

- Added `test-utils` feature to `apx_sdk` that enables `test-utils` feature on `apx_core`.
- Added `hostname()` method to `HttpUrl` type.

## [0.2.0] - 2024-10-03

### Added

- Added `is_collection` function to `utils` module.
- Re-export `apx_core` in `apx_sdk`.
- Re-export `http` in `apx_core::http_signatures`.

### Changed

- Allow `proof.verificationMethod` to be DID URL.
- Don't duck-type collections as "objects".
- Move `url_encode` and `url_decode` functions to `apx_core::url::common`.
- Accept 'ap' URLs with percent-encoded authority.
- Change `parse_http_signature` to accept `HeaderMap`.
- Changed MSRV to 1.65.0.

### Fixed

- Fixed incorrect reporting of object ID errors during fetching.
- Fixed incorrect processing of "created" value during FEP-8b32 proof verification.

## [0.1.0] - 2024-09-17

### Added

- Initial release.
