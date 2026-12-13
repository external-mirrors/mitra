# Contributing

## General

Mitra is developed according to these principles:

- Resilience. The primary function of Mitra is delivery of messages from publishers to audiences. It should be able to perform this task even in adversarial conditions.
- Anonymity and privacy. In its default configuration, Mitra shouldn't require any personal info (other than username or public key) or collect usage statistics. It also shouldn't reveal more information about the user than necessary.
- Self-hosting. If some feature depends on other service (such as blockchain node), that service must be free / open source software and it must be able to run on affordable hardware. No dependencies on proprietary services allowed.
- Low system requirements. The default configuration should work smoothly on a low-end VPS.
- Easy to operate. Installation and maintenance should be as simple as possible. Moderation tasks should be delegated to users to minimize administrative overhead.

## Before you start

If you want to propose a change, please create an [issue](https://codeberg.org/silverpill/mitra/issues) first and explain what you want to do (unless it's something trivial).

## Code

Simplicity is more important than minor performance improvements.

Avoid advanced language features unless there's a good reason to use them. The code should be comprehensible even to a Rust beginner.

### MSRV

This project has two distinct minimum versions:

- Hard MSRV: the version specified in `Cargo.toml`. The project won't compile on older versions of the Rust compiler.
- Soft MSRV: the recommended version for instance operators. It is higher than or equal to the Hard MSRV and is only increased during major releases.

The Hard MSRV must not be greater than the version of [rustc package](https://tracker.debian.org/pkg/rustc) in Debian testing.

### Dependencies

Try to minimize the number of dependencies.

Prefer libraries maintained by volunteers over those developed by for-profit companies.

### Code style

Run `cargo clippy` to check code automatically.

- Try to follow the existing style when adding new features.
- Use `expect()` to check invariants. Other errors should be handled.

`rustfmt` is not used in this project.

### Commits

Commits should be atomic (the tests should pass) and not too big. Commit messages should be informative.

For any notable change there should be an entry in [CHANGELOG.md](./CHANGELOG.md).

## Versioning

Versioning should be [semantic](https://semver.org/):

- `patch` - bugfixes
- `minor` - improvements and new features
- `major` - breaking changes

Pre-release versions should contain the `-dev` suffix.

Major releases should not include database migrations.
