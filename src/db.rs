use anyhow::{Context, Result, ensure};
use scribe::Page;
use serde_json::{Value, json};
use std::time::Duration;

pub struct Db {
    client: reqwest::Client,
    endpoint: String,
    password: String,
}
impl Db {
    pub fn new(endpoint: &str, password: String) -> Result<Self> {
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(5))
            .build()?;
        Ok(Self {
            client,
            endpoint: format!("{}/rpc", endpoint.trim_end_matches('/')),
            password,
        })
    }
    async fn run(&self, sql: &str, args: Value) -> Result<Value> {
        let mut res: Value = self
            .client
            .post(&self.endpoint)
            .basic_auth("scribe", Some(self.password.trim_end()))
            .header("surreal-auth-ns", "scribe")
            .header("surreal-auth-db", "scribe")
            .header("surreal-ns", "scribe")
            .header("surreal-db", "scribe")
            .header("accept", "application/json")
            .json(&json!({"id":1,"method":"query","params":[sql,args]}))
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        if sql.starts_with("SELECT")
            && res["result"][0]["kind"] == "NotFound"
            && res["result"][0]["details"]["kind"] == "Table"
        {
            return Ok(json!([]));
        }
        ensure!(
            res["result"][0]["status"] == "OK",
            "database query failed: {}",
            res["result"][0]["result"]
        );
        Ok(res["result"][0]["result"].take())
    }
    pub async fn hit(&self, host: &str, failed: bool, thin: bool) -> Result<()> {
        self.run(
            "UPSERT type::record('site', $host) SET host = $host, reads += 1,
             failures += $failed, thin += $thin, last_seen = time::now() RETURN NONE",
            json!({"host":host,"failed":failed as u8,"thin":thin as u8}),
        )
        .await?;
        Ok(())
    }
    pub async fn tune(&self, host: &str, selector: Option<String>) -> Result<()> {
        self.run(
            "UPSERT type::record('site', $host) SET host = $host, selector = $rule RETURN NONE",
            json!({"host":host,"rule":selector}),
        )
        .await?;
        Ok(())
    }
    pub async fn selector(&self, host: &str) -> Result<Option<String>> {
        let v = self
            .run(
                "SELECT selector FROM type::record('site',$host)",
                json!({"host":host}),
            )
            .await?;
        Ok(v[0]["selector"].as_str().map(str::to_owned))
    }
    pub async fn stats(&self) -> Result<Value> {
        self.run(
            "SELECT host, selector, reads, failures, thin, last_seen FROM site ORDER BY reads DESC LIMIT 100",
            json!({}),
        )
        .await
    }
    pub async fn get(&self, key: &str, stale: bool) -> Result<Option<Page>> {
        let v = self
            .run(
                "SELECT VALUE page FROM type::record('snapshot', $key)
             WHERE $stale OR fetched > time::now() - 15m",
                json!({"key":key,"stale":stale}),
            )
            .await?;
        v.as_array()
            .context("unexpected cache response")?
            .first()
            .map(|p| serde_json::from_value(p.clone()).map_err(Into::into))
            .transpose()
    }
    pub async fn save(&self, key: &str, page: &Page) -> Result<()> {
        self.run("UPSERT type::record('snapshot', $key) SET page = $page, fetched = time::now() RETURN NONE",json!({"key":key,"page":page})).await?;
        Ok(())
    }
    pub async fn search(&self, q: &str) -> Result<Value> {
        self.run("SELECT page.title AS title, page.source AS url FROM snapshot WHERE string::contains(string::lowercase(page.markdown),string::lowercase($q)) LIMIT 30",json!({"q":q})).await
    }
}
