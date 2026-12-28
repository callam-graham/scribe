use scribe::{Options, extract, render, tokens};
const DOC: &str = include_str!("fixtures/docs.html");
fn docs() -> String {
    extract(DOC, "https://example.org/docs/index", None)
        .unwrap()
        .markdown
}
#[test]
fn documentation() {
    let md = docs();
    for expected in [
        "# Install",
        "https://example.org/release",
        "```sh",
        "tool version",
        "| port   | 443     |",
    ] {
        assert!(md.contains(expected), "{md}")
    }
    for noise in ["cookies", "Unsubscribe", "Support", "#install"] {
        assert!(!md.contains(noise))
    }
}
#[test]
fn outline_and_sections() {
    let md = docs();
    let outline = render(
        &md,
        &Options {
            outline: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(outline.content, "1 # Install\n\n2 ## Network");
    let s = render(
        &md,
        &Options {
            section: Some(2),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(s.content.contains("443") && !s.content.contains("install"));
    assert!(
        render(
            &md,
            &Options {
                section: Some(3),
                ..Default::default()
            }
        )
        .is_err()
    );
}
#[test]
fn whole_blocks_within_budget() {
    let md = docs();
    for limit in 0..100 {
        let s = render(
            &md,
            &Options {
                max_tokens: Some(limit),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(tokens(&s.content), s.tokens);
        assert!(s.tokens <= limit);
        assert_eq!(s.content.matches("```").count() % 2, 0);
    }
}
#[test]
fn focus() {
    let md = docs();
    let out = render(
        &md,
        &Options {
            query: Some("TLS".into()),
            max_tokens: Some(18),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(
        out.content.contains("certificate")
            && out.content.contains("Network")
            && !out.content.contains("Install")
    );
    println!(
        "raw {} clean {} focused {}",
        tokens(DOC),
        tokens(&md),
        out.tokens
    )
}
#[test]
fn profile() {
    let input = "<main>keep</main><section>custom</section>";
    assert_eq!(
        extract(input, "", Some("section")).unwrap().markdown,
        "custom"
    );
    assert!(extract(input, "", Some("article")).is_err());
    assert!(
        extract("<script>nothing()</script>", "", None)
            .unwrap()
            .warning
            .is_some()
    );
}
#[test]
fn repeated_blocks() {
    assert_eq!(
        render(
            "hi\n\nhi",
            &Options {
                compact: true,
                ..Default::default()
            }
        )
        .unwrap()
        .content,
        "hi"
    );
}
#[test]
fn bounds() {
    assert!(extract(&" ".repeat(2097153), "", None).is_err());
    assert!(extract(&"<div>".repeat(135), "", None).is_err());
}
