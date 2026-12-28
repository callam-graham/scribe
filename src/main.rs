mod db;
mod service;
mod web;
use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use scribe::{Options, Page};
use serde_json::json;
use std::{io::Read, sync::Arc};
use web::App;

#[derive(Parser)]
#[command(version, about = "Read web pages as budgeted Markdown")]
struct Cli {
    #[arg(long, env = "SCRIBE_DB")]
    db: Option<String>,
    #[arg(long, env = "SCRIBE_PASSWORD_FILE", requires = "db")]
    password_file: Option<String>,
    #[arg(long, env = "SCRIBE_HOSTS", value_delimiter = ',')]
    hosts: Vec<String>,
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    cmd: Command,
}
#[derive(Subcommand)]
enum Command {
    Convert {
        #[arg(default_value = "-")]
        file: String,
        #[arg(long, default_value = "")]
        base: String,
        #[arg(long)]
        selector: Option<String>,
        #[command(flatten)]
        options: Options,
    },
    Read {
        url: String,
        #[arg(long)]
        refresh: bool,
        #[command(flatten)]
        options: Options,
    },
    Crawl {
        url: String,
        #[arg(long, default_value_t = 10)]
        limit: usize,
        #[arg(long, default_value_t = 2)]
        depth: usize,
    },
    /// Show the busiest hosts, thin pages and failed reads.
    Sites,
    /// Set a host-specific main content selector. Omit it to clear.
    Tune {
        host: String,
        selector: Option<String>,
    },
    Search {
        term: String,
    },
    Diff {
        url: String,
    },
    Serve {
        #[arg(long, default_value = "127.0.0.1:8787")]
        listen: String,
    },
    Mcp,
}
fn show(p: Page, opt: Options, json: bool) -> Result<()> {
    let out = scribe::render(&p.markdown, &opt)?;
    if json {
        println!(
            "{}",
            json!({"title":p.title,"source":p.source,"result":out,"warning":p.warning})
        )
    } else {
        if let Some(w) = p.warning {
            eprintln!("{w}")
        }
        if out.omitted_blocks > 0 {
            eprintln!(
                "{} tokens, {} blocks omitted",
                out.tokens, out.omitted_blocks
            )
        }
        println!("{}", out.content)
    }
    Ok(())
}
#[tokio::main(worker_threads = 2)]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let db = if let Some(url) = cli.db {
        Some(db::Db::new(
            &url,
            std::fs::read_to_string(cli.password_file.context("missing --password-file")?)?,
        )?)
    } else {
        None
    };
    let app = Arc::new(App {
        db,
        hosts: cli.hosts,
        slots: tokio::sync::Semaphore::new(2),
    });
    let database = || app.db.as_ref().context("requires --db and --password-file");
    match cli.cmd {
        Command::Convert {
            file,
            base,
            selector,
            options,
        } => {
            let input: Box<dyn Read> = if file == "-" {
                Box::new(std::io::stdin())
            } else {
                Box::new(std::fs::File::open(file)?)
            };
            let mut text = String::new();
            input.take(2097153).read_to_string(&mut text)?;
            show(
                scribe::extract(&text, &base, selector.as_deref())?,
                options,
                cli.json,
            )?
        }
        Command::Read {
            url,
            refresh,
            options,
        } => show(app.read(&url, refresh, false).await?, options, cli.json)?,
        Command::Crawl { url, limit, depth } => app.crawl(&url, limit, depth).await?,
        Command::Tune { host, selector } => {
            ensure!(
                app.url(&format!("https://{host}/"))?.domain() == Some(host.as_str()),
                "expected lowercase domain"
            );
            if let Some(s) = &selector {
                ensure!(scraper::Selector::parse(s).is_ok(), "invalid selector")
            }
            database()?.tune(&host, selector).await?
        }
        Command::Sites => println!("{}", database()?.stats().await?),
        Command::Search { term } => println!("{}", database()?.search(&term).await?),
        Command::Diff { url } => {
            let u = app.url(&url)?;
            let old = database()?
                .get(u.as_str(), true)
                .await?
                .context("no previous snapshot")?;
            let new = app.read(&url, true, false).await?;
            println!(
                "{}",
                similar::TextDiff::from_lines(&old.markdown, &new.markdown)
                    .unified_diff()
                    .header("previous", "current")
            );
        }
        Command::Serve { listen } => {
            ensure!(!app.hosts.is_empty(), "set --hosts for the HTTP service");
            service::serve(app, listen).await?
        }
        Command::Mcp => service::mcp(app).await?,
    }
    Ok(())
}
