use super::Block;
fn words(s: &str) -> impl Iterator<Item = String> + '_ {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase)
}
// BM25 over passages, with headings included as context.
pub(super) fn order(items: &[Block], query: Option<&str>) -> Vec<usize> {
    let Some(q) = query else {
        return (0..items.len()).collect();
    };
    let terms: std::collections::HashSet<_> = words(q).take(32).collect();
    let mut df = std::collections::HashMap::new();
    let mut total = 0;
    let mut docs = vec![];
    for b in items {
        let mut freq = std::collections::BTreeMap::new();
        let mut len = 0;
        for word in words(b.heading).chain(words(&b.body)) {
            len += 1;
            if terms.contains(&word) {
                *freq.entry(word).or_insert(0) += 1;
            }
        }
        total += len;
        for term in freq.keys() {
            *df.entry(term.clone()).or_insert(0) += 1;
        }
        docs.push((freq, len));
    }
    let n = items.len() as f64;
    let avg = total.max(1) as f64 / n;
    let mut ranks = vec![];
    for (i, (freq, len)) in docs.iter().enumerate() {
        if freq.is_empty() {
            continue;
        }
        let mut score = 0.0;
        for (term, count) in freq {
            let hits = df[term] as f64;
            let tf = *count as f64;
            score += ((n + 1.) / (hits + 0.5)).ln() * tf * 2.2
                / (tf + 1.2 * (0.25 + 0.75 * (*len as f64) / avg));
        }
        ranks.push((i, score));
    }
    ranks.sort_by(|a, b| b.1.total_cmp(&a.1));
    ranks.into_iter().map(|r| r.0).collect()
}
