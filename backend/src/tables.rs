//! Minimal Azure Table Storage client: create a table, insert an entity, query entities.
//!
//! Microsoft has no official Rust SDK for Table Storage, and we need only three calls, so
//! this talks to the REST API directly with Shared Key Lite authentication.
//! <https://learn.microsoft.com/rest/api/storageservices/table-service-rest-api>

use anyhow::{anyhow, Context, Result};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use hmac::{Hmac, Mac};
use serde_json::{Map, Value};
use sha2::Sha256;

const API_VERSION: &str = "2019-02-02";

#[derive(Clone)]
pub struct TableClient {
    http: reqwest::Client,
    account: String,
    key: Vec<u8>,
    /// e.g. `https://acct.table.core.windows.net`, or the emulator's
    /// `http://127.0.0.1:10002/devstoreaccount1`. No trailing slash.
    endpoint: String,
    table: String,
}

impl TableClient {
    /// Builds a client from a standard Azure Storage connection string, e.g.
    /// `DefaultEndpointsProtocol=https;AccountName=..;AccountKey=..;EndpointSuffix=core.windows.net`
    /// (an explicit `TableEndpoint=` wins, which is how the local emulator is reached).
    pub fn from_connection_string(conn: &str, table: &str) -> Result<Self> {
        let mut parts = std::collections::HashMap::new();
        for part in conn.split(';').filter(|p| !p.trim().is_empty()) {
            let (k, v) = part
                .split_once('=')
                .ok_or_else(|| anyhow!("malformed connection string segment"))?;
            parts.insert(k.trim().to_string(), v.trim().to_string());
        }
        let account = parts
            .get("AccountName")
            .ok_or_else(|| anyhow!("connection string has no AccountName"))?
            .clone();
        let key = B64
            .decode(
                parts
                    .get("AccountKey")
                    .ok_or_else(|| anyhow!("connection string has no AccountKey"))?,
            )
            .context("AccountKey is not valid base64")?;
        let endpoint = match parts.get("TableEndpoint") {
            Some(e) => e.trim_end_matches('/').to_string(),
            None => {
                let protocol = parts
                    .get("DefaultEndpointsProtocol")
                    .map(String::as_str)
                    .unwrap_or("https");
                let suffix = parts
                    .get("EndpointSuffix")
                    .map(String::as_str)
                    .unwrap_or("core.windows.net");
                format!("{protocol}://{account}.table.{suffix}")
            }
        };
        let http = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(15))
            .build()?;
        Ok(Self {
            http,
            account,
            key,
            endpoint,
            table: table.to_string(),
        })
    }

    /// Shared Key Lite: sign `date \n /{account}{url path}` with HMAC-SHA256.
    fn authorization(&self, date: &str, url_path: &str) -> String {
        let string_to_sign = format!("{date}\n/{}{url_path}", self.account);
        let mut mac = Hmac::<Sha256>::new_from_slice(&self.key).expect("HMAC accepts any key");
        mac.update(string_to_sign.as_bytes());
        let sig = B64.encode(mac.finalize().into_bytes());
        format!("SharedKeyLite {}:{sig}", self.account)
    }

    fn request(&self, method: reqwest::Method, resource: &str) -> reqwest::RequestBuilder {
        let url = format!("{}/{resource}", self.endpoint);
        let path = reqwest::Url::parse(&url)
            .map(|u| u.path().to_string())
            .unwrap_or_default();
        let date = chrono::Utc::now()
            .format("%a, %d %b %Y %H:%M:%S GMT")
            .to_string();
        self.http
            .request(method, url)
            .header("x-ms-date", &date)
            .header("x-ms-version", API_VERSION)
            .header("Accept", "application/json;odata=nometadata")
            .header("DataServiceVersion", "3.0;NetFx")
            .header("Authorization", self.authorization(&date, &path))
    }

    /// Creates the table if it doesn't exist yet.
    pub async fn ensure_table(&self) -> Result<()> {
        let resp = self
            .request(reqwest::Method::POST, "Tables")
            .header("Content-Type", "application/json")
            .header("Prefer", "return-no-content")
            .body(serde_json::json!({ "TableName": self.table }).to_string())
            .send()
            .await
            .context("creating table")?;
        match resp.status().as_u16() {
            200..=299 | 409 => Ok(()), // 409: already exists
            s => Err(anyhow!(
                "create table returned {s}: {}",
                resp.text().await.unwrap_or_default()
            )),
        }
    }

    pub async fn insert(&self, entity: &Map<String, Value>) -> Result<()> {
        let resp = self
            .request(reqwest::Method::POST, &self.table)
            .header("Content-Type", "application/json")
            .header("Prefer", "return-no-content")
            .body(Value::Object(entity.clone()).to_string())
            .send()
            .await
            .context("inserting entity")?;
        if resp.status().is_success() {
            Ok(())
        } else {
            Err(anyhow!(
                "insert returned {}: {}",
                resp.status(),
                resp.text().await.unwrap_or_default()
            ))
        }
    }

    pub fn table_name(&self) -> &str {
        &self.table
    }

    /// The same account, another table.
    pub fn with_table(&self, table: &str) -> Self {
        Self {
            table: table.to_string(),
            ..self.clone()
        }
    }

    fn entity_resource(&self, partition: &str, row: &str) -> String {
        // Keys here are our own slugs (letters, digits, dashes), so no quote escaping needed.
        format!("{}(PartitionKey='{partition}',RowKey='{row}')", self.table)
    }

    /// One entity and its ETag, or None if it doesn't exist.
    pub async fn get(
        &self,
        partition: &str,
        row: &str,
    ) -> Result<Option<(Map<String, Value>, String)>> {
        let resp = self
            .request(reqwest::Method::GET, &self.entity_resource(partition, row))
            .send()
            .await
            .context("reading entity")?;
        if resp.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !resp.status().is_success() {
            return Err(anyhow!(
                "get returned {}: {}",
                resp.status(),
                resp.text().await.unwrap_or_default()
            ));
        }
        let etag = resp
            .headers()
            .get("ETag")
            .and_then(|v| v.to_str().ok())
            .ok_or_else(|| anyhow!("entity has no ETag"))?
            .to_string();
        let body: Value = resp.json().await.context("parsing entity")?;
        let entity = body
            .as_object()
            .cloned()
            .ok_or_else(|| anyhow!("entity is not an object"))?;
        Ok(Some((entity, etag)))
    }

    /// Replaces an entity only if it is unchanged since `etag` was read.
    /// Ok(false) means someone else changed it first: read again and retry.
    pub async fn replace_if_match(
        &self,
        partition: &str,
        row: &str,
        entity: &Map<String, Value>,
        etag: &str,
    ) -> Result<bool> {
        let resp = self
            .request(reqwest::Method::PUT, &self.entity_resource(partition, row))
            .header("Content-Type", "application/json")
            .header("If-Match", etag)
            .body(Value::Object(entity.clone()).to_string())
            .send()
            .await
            .context("replacing entity")?;
        match resp.status().as_u16() {
            200..=299 => Ok(true),
            412 => Ok(false),
            s => Err(anyhow!(
                "replace returned {s}: {}",
                resp.text().await.unwrap_or_default()
            )),
        }
    }

    /// Inserts an entity unless one with the same keys exists. Ok(false) means it existed.
    pub async fn insert_new(&self, entity: &Map<String, Value>) -> Result<bool> {
        match self.insert(entity).await {
            Ok(()) => Ok(true),
            Err(e) if e.to_string().contains("409") => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// All entities matching an OData `$filter`, following continuation tokens.
    pub async fn query(&self, filter: &str) -> Result<Vec<Map<String, Value>>> {
        let mut out = Vec::new();
        let mut next: Option<(String, Option<String>)> = None;
        loop {
            let mut params = vec![("$filter".to_string(), filter.to_string())];
            if let Some((pk, rk)) = &next {
                params.push(("NextPartitionKey".into(), pk.clone()));
                if let Some(rk) = rk {
                    params.push(("NextRowKey".into(), rk.clone()));
                }
            }
            let resp = self
                .request(reqwest::Method::GET, &format!("{}()", self.table))
                .query(&params)
                .send()
                .await
                .context("querying entities")?;
            if !resp.status().is_success() {
                return Err(anyhow!(
                    "query returned {}: {}",
                    resp.status(),
                    resp.text().await.unwrap_or_default()
                ));
            }
            let header = |name: &str| {
                resp.headers()
                    .get(name)
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_string)
            };
            let next_pk = header("x-ms-continuation-NextPartitionKey");
            let next_rk = header("x-ms-continuation-NextRowKey");
            let body: Value = resp.json().await.context("parsing query response")?;
            if let Some(rows) = body.get("value").and_then(Value::as_array) {
                out.extend(rows.iter().filter_map(|r| r.as_object().cloned()));
            }
            match next_pk {
                Some(pk) => next = Some((pk, next_rk)),
                None => return Ok(out),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // The Azure Storage emulator's well-known development account.
    const DEV: &str = "DefaultEndpointsProtocol=http;AccountName=devstoreaccount1;AccountKey=Eby8vdM02xNOcqFlqUwJPLlmEtlCDXJ1OUzFT50uSRZ6IFsuFq2UVErCz4I6tq/K1SZFPTOtr/KBHBeksoGMGw==;TableEndpoint=http://127.0.0.1:10002/devstoreaccount1;";

    #[test]
    fn parses_connection_strings() {
        let c = TableClient::from_connection_string(
            "DefaultEndpointsProtocol=https;AccountName=acct;AccountKey=a2V5;EndpointSuffix=core.windows.net",
            "t",
        )
        .unwrap();
        assert_eq!(c.endpoint, "https://acct.table.core.windows.net");
        assert_eq!(c.key, b"key");

        let c = TableClient::from_connection_string(DEV, "t").unwrap();
        assert_eq!(c.endpoint, "http://127.0.0.1:10002/devstoreaccount1");
        assert!(TableClient::from_connection_string("AccountName=x", "t").is_err());
    }

    #[test]
    fn signs_with_account_and_path() {
        let c =
            TableClient::from_connection_string("AccountName=acct;AccountKey=a2V5", "t").unwrap();
        // HMAC-SHA256("key", "Mon, 01 Jan 2024 00:00:00 GMT\n/acct/t"), base64.
        let mut mac = Hmac::<Sha256>::new_from_slice(b"key").unwrap();
        mac.update(b"Mon, 01 Jan 2024 00:00:00 GMT\n/acct/t");
        let expected = B64.encode(mac.finalize().into_bytes());
        assert_eq!(
            c.authorization("Mon, 01 Jan 2024 00:00:00 GMT", "/t"),
            format!("SharedKeyLite acct:{expected}")
        );
    }
}
