//! Offline extraction and budgeted, query-aware rendering.
mod rank;
use anyhow::{Context, Result, ensure};
use scraper::{Html, Node, Selector};
use serde::{Deserialize, Serialize};
use url::Url;

#[derive(Clone, Default, Serialize, Deserialize, Debug)]
pub struct Page {
    pub title: String,
    pub selector: Option<String>,
    pub source: String,
    pub markdown: String,
    pub links: Vec<String>,
    pub warning: Option<String>,
}

pub fn extract(input: &str, source: &str, selector: Option<&str>) -> Result<Page> {
    ensure!(input.len() <= 2_097_152, "input exceeds 2 MiB");
    let mut dom = Html::parse_document(input);
    ensure!(
        dom.tree
            .nodes()
            .all(|n| n.ancestors().take(129).count() <= 128),
        "HTML too deeply nested"
    );
    let select = |s: &str| Selector::parse(s).map_err(|_| anyhow::anyhow!("invalid selector {s}"));
    let title = dom
        .select(&select("title")?)
        .next()
        .map(|n| n.text().collect())
        .unwrap_or_default();
    let base = Url::parse(source).ok().map(|u| {
        dom.select(&select("base[href]").unwrap())
            .next()
            .and_then(|n| u.join(n.attr("href")?).ok())
            .unwrap_or(u)
    });
    let mut links = std::collections::BTreeSet::new();
    let trash = select(
        "script,style,noscript,template,svg,iframe,nav,footer,[hidden],[aria-hidden=true],[role=navigation],[role=banner],body > header,.sidebar,.advertisement,.cookie-banner,#cookie-banner,#onetrust-banner-sdk,.toc,.breadcrumbs,.mw-editsection,.edit-page-link",
    )?;
    let ids: Vec<_> = dom.select(&trash).map(|n| n.id()).collect();
    for id in ids {
        dom.tree.get_mut(id).unwrap().detach();
    }
    // Documentation generators often repeat the whole page URL on every heading.
    let anchors = select(
        "h1 a[href^='#'],h2 a[href^='#'],h3 a[href^='#'],h4 a[href^='#'],h5 a[href^='#'],h6 a[href^='#']",
    )?;
    let ids: Vec<_> = dom
        .root_element()
        .select(&anchors)
        .map(|n| n.id())
        .collect();
    for id in ids {
        if let Node::Element(el) = dom.tree.get_mut(id).unwrap().value() {
            el.attrs.retain(|(name, _)| &*name.local != "href");
        }
    }
    let ids: Vec<_> = dom
        .root_element()
        .select(&select("a[href],img[src]")?)
        .map(|n| n.id())
        .collect();
    let mut expanded = 0;
    for id in ids {
        let mut node = dom.tree.get_mut(id).unwrap();
        if let Node::Element(el) = node.value() {
            for (key, v) in &mut el.attrs {
                if !matches!(key.local.as_ref(), "href" | "src") {
                    continue;
                }
                if let Ok(mut u) = Url::options().base_url(base.as_ref()).parse(v) {
                    if !matches!(u.scheme(), "https" | "http") {
                        *v = "".into();
                        continue;
                    }
                    expanded += u.as_str().len();
                    ensure!(expanded <= 4194304, "expanded link data exceeds 4 MiB");
                    *v = u.as_str().into();
                    if &*key.local == "href" && links.len() < 2000 {
                        u.set_fragment(None);
                        links.insert(u.to_string());
                    }
                }
            }
        }
    }
    let html = if let Some(s) = selector {
        dom.root_element()
            .select(&select(s)?)
            .next()
            .context("selector did not match")?
            .html()
    } else {
        [
            "article.markdown-body, #mw-content-text",
            "main,[role=main]",
            "article",
            "body",
        ]
        .iter()
        .find_map(|s| {
            let sel = select(s).unwrap();
            let mut nodes = dom.root_element().select(&sel);
            let first = nodes.next()?;
            nodes.next().is_none().then(|| first.html())
        })
        .context("missing content")?
    };
    let markdown = htmd::convert(&html)?;
    let warning = (markdown.trim().is_empty()
        || (markdown.len() < 300 && markdown.to_lowercase().contains("enable javascript")))
    .then(|| "Little or no readable content. JavaScript may be required.".into());
    Ok(Page {
        title,
        selector: selector.map(str::to_owned),
        markdown,
        source: source.into(),
        links: links.into_iter().collect(),
        warning,
    })
}

#[derive(Default, Clone, Deserialize, clap::Args)]
#[serde(default)]
pub struct Options {
    #[arg(long)]
    pub query: Option<String>,
    #[arg(long)]
    pub section: Option<usize>,
    #[arg(long)]
    pub max_tokens: Option<usize>,
    #[arg(long)]
    pub outline: bool,
    #[arg(long)]
    pub compact: bool,
}
#[derive(Serialize, Debug)]
pub struct Output {
    pub content: String,
    pub tokens: usize,
    pub omitted_blocks: usize,
}
pub fn tokens(s: &str) -> usize {
    tiktoken_rs::cl100k_base_singleton().count_ordinary(s)
}

struct Block<'a> {
    section: usize,
    heading: &'a str,
    body: String,
}
fn blocks(md: &str) -> Vec<Block<'_>> {
    let mut out = vec![];
    let mut section = 0;
    let mut heading = "";
    let mut body = String::new();
    let mut fence = None;
    for line in md.lines().chain([""]) {
        let t = line.trim_start();
        let level = line.len() - line.trim_start_matches('#').len();
        let header = fence.is_none() && (1..=6).contains(&level) && line[level..].starts_with(' ');
        if fence.is_none() && (header || t.is_empty()) {
            if !body.is_empty() {
                out.push(Block {
                    section,
                    heading,
                    body: std::mem::take(&mut body),
                });
            }
            if header {
                section += 1;
                heading = line;
                out.push(Block {
                    section,
                    heading,
                    body: String::new(),
                });
            }
            continue;
        }
        if let Some((ch, n)) = fence {
            if t.trim_end().len() >= n && t.trim_end().chars().all(|c| c == ch) {
                fence = None
            }
        } else if t.starts_with("```") || t.starts_with("~~~") {
            let ch = t.chars().next().unwrap();
            fence = Some((ch, t.chars().take_while(|c| *c == ch).count()));
        }
        if !body.is_empty() {
            body.push('\n')
        }
        body.push_str(line);
    }
    if !body.is_empty() {
        out.push(Block {
            section,
            heading,
            body,
        });
    }
    out
}
pub fn render(md: &str, opt: &Options) -> Result<Output> {
    ensure!(
        md.len() <= 8_388_608 && md.lines().take(100001).count() <= 100000,
        "document too large"
    );
    let mut items = blocks(md);
    ensure!(
        items.iter().map(|b| b.heading.len()).sum::<usize>() <= 16777216,
        "heading context too large"
    );
    if let Some(id) = opt.section {
        items.retain(|b| b.section == id);
        ensure!(!items.is_empty(), "unknown section")
    }
    if opt.outline {
        items.retain(|b| b.body.is_empty());
        for b in &mut items {
            b.body = format!("{} {}", b.section, b.heading);
            b.heading = "";
        }
    }
    let mut seen = std::collections::HashSet::new();
    if opt.compact {
        items.retain(|b| {
            b.body.is_empty()
                || b.body.starts_with("```")
                || seen.insert((b.section, b.body.clone()))
        });
    }
    if opt.query.is_some() && !opt.outline {
        items.retain(|b| !b.body.is_empty());
    }
    let order = rank::order(&items, opt.query.as_deref());
    let mut remaining = opt.max_tokens.unwrap_or(usize::MAX);
    let mut sections = std::collections::HashSet::new();
    let mut keep = vec![false; items.len()];
    for i in order {
        let b = &items[i];
        if b.body.is_empty() && sections.contains(&b.section) {
            keep[i] = true;
            continue;
        }
        let cost = tokens(&b.body)
            + if sections.contains(&b.section) {
                0
            } else {
                tokens(b.heading)
            }
            + usize::from(!sections.is_empty())
            + usize::from(
                !b.heading.is_empty() && !b.body.is_empty() && !sections.contains(&b.section),
            );
        if cost <= remaining {
            remaining -= cost;
            sections.insert(b.section);
            keep[i] = true;
        }
    }
    let mut parts = vec![];
    sections.clear();
    let mut omitted_blocks = 0;
    for (b, ok) in items.iter().zip(keep) {
        if !ok {
            if !b.body.is_empty() {
                omitted_blocks += 1
            }
            continue;
        }
        if sections.insert(b.section) && !b.heading.is_empty() {
            parts.push(b.heading);
        }
        if !b.body.is_empty() {
            parts.push(&b.body)
        }
    }
    let mut content = parts.join("\n\n");
    let mut count = tokens(&content);
    while count > opt.max_tokens.unwrap_or(usize::MAX) {
        parts.pop();
        omitted_blocks += 1;
        content = parts.join("\n\n");
        count = tokens(&content);
    }
    Ok(Output {
        content,
        tokens: count,
        omitted_blocks,
    })
}
