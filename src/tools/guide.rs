//! Usage guide shipped inside the binary.

const TOPICS: [(&str, &str); 6] = [
    ("overview", include_str!("../guide/overview.md")),
    ("profile", include_str!("../guide/profile.md")),
    ("market", include_str!("../guide/market.md")),
    ("wiki", include_str!("../guide/wiki.md")),
    ("forum", include_str!("../guide/forum.md")),
    ("context", include_str!("../guide/context.md")),
];

pub fn run(topic: Option<&str>) -> String {
    let topic = topic.map(str::trim).unwrap_or("overview");
    TOPICS
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(topic))
        .map(|(_, text)| text.to_string())
        .unwrap_or_else(|| {
            let names: Vec<_> = TOPICS.iter().map(|(name, _)| *name).collect();
            format!("unknown topic '{topic}', available: {}", names.join(", "))
        })
}
