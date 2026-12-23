use std::path::Path;

use deadpool_postgres::Pool;
use rustls::{
    client::ClientConfig as TlsClientConfig,
    RootCertStore,
};
use rustls_pki_types::{
    pem::PemObject,
    CertificateDer,
};
use tokio_postgres::{
    config::{Config as DatabaseConfig},
    Client,
};
use tokio_postgres_rustls::MakeRustlsConnect;

#[derive(thiserror::Error, Debug)]
pub enum DatabaseConnectionError {
    #[error("certificate error")]
    CertificateError,

    #[error(transparent)]
    PostgresError(#[from] tokio_postgres::Error),

    #[error(transparent)]
    PoolError(#[from] deadpool::managed::BuildError),
}

fn create_tls_config(root_store: RootCertStore) -> TlsClientConfig {
    #[expect(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    TlsClientConfig::builder_with_provider(provider.into())
        .with_safe_default_protocol_versions()
        .expect("safe defaults should be supported by provider")
        .with_root_certificates(root_store)
        .with_no_client_auth()
}

fn create_tls_connector(
    ca_file_path: &Path,
) -> Result<MakeRustlsConnect, DatabaseConnectionError> {
    let mut root_store = RootCertStore::empty();
    let ca_file = std::fs::File::open(ca_file_path)
        .map_err(|_| DatabaseConnectionError::CertificateError)?;
    let mut ca_file_reader = std::io::BufReader::new(ca_file);
    for maybe_item in CertificateDer::pem_reader_iter(&mut ca_file_reader) {
        let reader = maybe_item
            .map_err(|_| DatabaseConnectionError::CertificateError)?;
        root_store.add(reader)
            .map_err(|_| DatabaseConnectionError::CertificateError)?;
    };
    let tls_config = create_tls_config(root_store);
    let connector = MakeRustlsConnect::new(tls_config);
    Ok(connector)
}

pub(super) async fn create_database_client_from_config(
    db_config: &DatabaseConfig,
    ca_file_path: Option<&Path>,
) -> Result<Client, DatabaseConnectionError> {
    let client = if let Some(ca_file_path) = ca_file_path {
        let connector = create_tls_connector(ca_file_path)?;
        let (client, connection) = db_config.connect(connector).await?;
        tokio::spawn(async move {
            if let Err(err) = connection.await {
                log::error!("connection with tls error: {}", err);
            };
        });
        client
    } else {
        let (client, connection) = db_config.connect(tokio_postgres::NoTls).await?;
        tokio::spawn(async move {
            if let Err(err) = connection.await {
                log::error!("connection error: {}", err);
            };
        });
        client
    };
    Ok(client)
}

pub async fn create_database_client(
    database_url: &str,
    ca_file_path: Option<&Path>,
) -> Result<Client, DatabaseConnectionError> {
    let database_config = database_url.parse()?;
    create_database_client_from_config(&database_config, ca_file_path).await
}

pub fn create_database_connection_pool(
    database_url: &str,
    ca_file_path: Option<&Path>,
    pool_size: usize,
) -> Result<Pool, DatabaseConnectionError> {
    let database_config = database_url.parse()?;
    let manager = if let Some(ca_file_path) = ca_file_path {
        let connector = create_tls_connector(ca_file_path)?;
        deadpool_postgres::Manager::new(
            database_config,
            connector,
        )
    } else {
        deadpool_postgres::Manager::new(
            database_config,
            tokio_postgres::NoTls,
        )
    };
    let db_pool = Pool::builder(manager)
        .max_size(pool_size)
        .build()?;
    Ok(db_pool)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_create_tls_config() {
        let root_store = RootCertStore::empty();
        let _tls_config = create_tls_config(root_store);
    }
}
