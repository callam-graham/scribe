use crate::db::Db;
use anyhow::{Context, Result, bail, ensure};
use reqwest::header;
use scribe::Page;
use std::{net::IpAddr, time::Duration};
use url::Url;

pub struct App {
    pub db: Option<Db>,
    pub hosts: Vec<String>,
    pub slots: tokio::sync::Semaphore,
}
fn public(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(v) => {
            let [a, b, c, _] = v.octets();
            !v.is_private()
                && !v.is_loopback()
                && !v.is_link_local()
                && !v.is_documentation()
                && a != 0
                && a < 224
                && !(a == 100 && (64..128).contains(&b))
                && !(a == 198 && (18..=19).contains(&b))
                && !(a == 192 && b == 0 && c == 0)
        }
        IpAddr::V6(v) => {
            let [a, b, ..] = v.segments();
            (0x2000..0x4000).contains(&a)
                && a != 0x2002
                && !(a == 0x2001 && (b < 512 || b == 0xdb8))
        }
    }
}
impl App {
    pub fn url(&self, s: &str) -> Result<Url> {
        ensure!(s.len() <= 8192, "URL too long");
        let mut u = Url::parse(s)?;
        ensure!(
            matches!(u.scheme(), "http" | "https")
                && u.port().is_none()
                && u.username().is_empty()
                && u.password().is_none(),
            "expected HTTP(S) URL without credentials or custom port"
        );
        let host = u.domain().context("expected a domain name")?;
        ensure!(
            self.hosts.is_empty() || self.hosts.iter().any(|h| h == host),
            "host outside allowlist"
        );
        u.set_fragment(None);
        Ok(u)
    }
    pub async fn fetch(&self, mut u: Url, crawl: bool) -> Result<(Url, String, String, bool)> {
        for _ in 0..6 {
            let host = u.domain().context("missing domain")?;
            let addr = tokio::net::lookup_host((host, u.port_or_known_default().unwrap()))
                .await?
                .find(|a| public(a.ip()))
                .context("no public address")?;
            let client = reqwest::Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .resolve(host, addr)
                .user_agent("Scribe/0.1")
                .timeout(Duration::from_secs(12))
                .build()?;
            let r = client.get(u.clone()).send().await?;
            if r.status().is_redirection() {
                ensure!(!crawl, "crawl skips redirects");
                u = self.url(
                    u.join(
                        r.headers()
                            .get(header::LOCATION)
                            .context("redirect without location")?
                            .to_str()?,
                    )?
                    .as_str(),
                )?;
                continue;
            }
            let mut r = r.error_for_status()?;
            let mime = r
                .headers()
                .get(header::CONTENT_TYPE)
                .and_then(|h| h.to_str().ok())
                .unwrap_or("text/html")
                .to_ascii_lowercase();
            ensure!(
                mime.starts_with("text/")
                    || mime.starts_with("application/json")
                    || mime.starts_with("application/xhtml"),
                "unsupported media type"
            );
            let cache = u.query().is_none()
                && !r.headers().get_all(header::CACHE_CONTROL).iter().any(|h| {
                    ["private", "no-store", "no-cache"]
                        .iter()
                        .any(|s| h.to_str().unwrap_or("").to_lowercase().contains(s))
                });
            let mut buf = vec![];
            while let Some(chunk) = r.chunk().await? {
                ensure!(buf.len() + chunk.len() <= 2097152, "response exceeds 2 MiB");
                buf.extend(chunk);
            }
            return Ok((u, String::from_utf8(buf)?, mime, cache));
        }
        bail!("too many redirects")
    }
    pub async fn read(&self, url: &str, refresh: bool, crawl: bool) -> Result<Page> {
        let u = self.url(url)?;
        let _slot = self.slots.acquire().await?;
        let result = tokio::time::timeout(Duration::from_secs(25), self.load(&u, refresh, crawl))
            .await
            .unwrap_or_else(|_| Err(anyhow::anyhow!("fetch timed out")));
        if !crawl
            && let Some(db) = &self.db
            && let Err(e) = db
                .hit(
                    u.domain().unwrap(),
                    result.is_err(),
                    result
                        .as_ref()
                        .is_ok_and(|p| p.warning.is_some() || p.markdown.len() < 150),
                )
                .await
        {
            eprintln!("usage unavailable: {e}")
        }
        result
    }
    async fn load(&self, u: &Url, refresh: bool, crawl: bool) -> Result<Page> {
        let selector = if let Some(db) = &self.db {
            match db.selector(u.domain().unwrap()).await {
                Ok(rule) => rule,
                Err(e) => {
                    eprintln!("site rules unavailable: {e}");
                    None
                }
            }
        } else {
            None
        };
        if !refresh
            && !crawl
            && u.query().is_none()
            && let Some(db) = &self.db
        {
            match db.get(u.as_str(), false).await {
                Ok(Some(p)) if p.selector == selector && self.url(&p.source).is_ok() => {
                    return Ok(p);
                }
                Err(e) => eprintln!("cache unavailable: {e}"),
                _ => {}
            }
        }
        let (end, text, mime, cache) = self.fetch(u.clone(), crawl).await?;
        let page = if mime.contains("html") {
            tokio::task::spawn_blocking(move || {
                scribe::extract(&text, end.as_str(), selector.as_deref())
            })
            .await??
        } else {
            Page {
                markdown: text,
                source: end.to_string(),
                ..Default::default()
            }
        };
        if cache
            && u.query().is_none()
            && let Some(db) = &self.db
            && let Err(e) = db.save(u.as_str(), &page).await
        {
            eprintln!("cache write failed: {e}")
        }
        Ok(page)
    }
    pub async fn crawl(&self, start: &str, limit: usize, depth: usize) -> Result<()> {
        use std::collections::{HashSet, VecDeque};
        let root = self.url(start)?;
        let robots = root.join("/robots.txt")?;
        let rules = match self.fetch(robots, true).await {
            Ok((_, s, ..)) => s,
            Err(e)
                if e.downcast_ref::<reqwest::Error>().and_then(|e| e.status())
                    == Some(reqwest::StatusCode::NOT_FOUND) =>
            {
                String::new()
            }
            Err(e) => return Err(e),
        };
        let mut seen = HashSet::from([root.clone()]);
        let mut queue = VecDeque::from([(root.clone(), 0)]);
        let mut tries = 0;
        while let Some((u, d)) = queue.pop_front() {
            if tries >= limit {
                break;
            }
            if !robotstxt::DefaultMatcher::default().one_agent_allowed_by_robots(
                &rules,
                "Scribe",
                u.as_str(),
            ) {
                continue;
            }
            tries += 1;
            tokio::time::sleep(Duration::from_secs(1)).await;
            let page = match self.read(u.as_str(), true, true).await {
                Ok(p) => p,
                Err(e) => {
                    eprintln!("skipped {u}: {e}");
                    continue;
                }
            };
            println!("{}", serde_json::to_string(&page)?);
            if d < depth {
                for link in page.links {
                    if seen.len() >= 1000 {
                        break;
                    }
                    if let Ok(next) = self.url(&link)
                        && next.origin() == root.origin()
                        && seen.insert(next.clone())
                    {
                        queue.push_back((next, d + 1))
                    }
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scope() {
        let app = App {
            db: None,
            hosts: vec!["docs.example.org".into()],
            slots: tokio::sync::Semaphore::new(1),
        };
        assert_eq!(
            app.url("https://docs.example.org/a#b").unwrap().as_str(),
            "https://docs.example.org/a"
        );
        for url in [
            "https://example.org",
            "file:///a",
            "http://docs.example.org:8000",
            "http://user@docs.example.org",
            "https://127.0.0.1",
        ] {
            assert!(app.url(url).is_err())
        }
        for ip in [
            "127.0.0.1",
            "::1",
            "169.254.169.254",
            "::ffff:192.168.1.1",
            "fc00::1",
            "10.1.2.3",
        ] {
            assert!(!public(ip.parse().unwrap()))
        }
    }
}
