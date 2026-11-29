//! Search and reading of the SkyBlock sections of the Hypixel forums (public guest access).

use std::{collections::HashSet, sync::Arc, time::Duration};

use anyhow::{Context, Result, anyhow, bail};
use reqwest::{
    StatusCode,
    header::{COOKIE, SET_COOKIE},
};
use scraper::{ElementRef, Html, Selector};

use crate::{
    App,
    args::{ForumSearchArgs, ForumThreadArgs, check_text},
    cache::Cache,
    format::{finish, paged},
    html,
    tools::wiki::wrap,
};

const SITE: &str = "https://hypixel.net";
/// SkyBlock general discussion, community help, patch notes, ideas and off topic.
const SECTIONS: [u32; 5] = [157, 196, 158, 195, 198];
const SEARCH_TTL: Duration = Duration::from_secs(600);
const THREAD_TTL: Duration = Duration::from_secs(300);
const SNIPPET_CHARS: usize = 140;
const MAX_PAGE: u32 = 1000;
/// Earlier result pages checked for threads already listed.
const REPEAT_PAGES: u32 = 5;

pub struct Forum {
    searches: Cache<String>,
    threads: Cache<String>,
}

impl Forum {
    pub fn new() -> Self {
        Self {
            searches: Cache::new(SEARCH_TTL),
            threads: Cache::new(THREAD_TTL),
        }
    }
}

pub async fn search(app: &App, args: &ForumSearchArgs) -> Result<String> {
    check_text("query", &args.query, r#"{"query": "lily pad farm"}"#)?;
    let query = args.query.trim();
    let page = page_number(args.page)?;
    let document = result_page(app, args, query, page).await?;
    // Full text search lists posts, so one thread comes back page after page.
    let mut listed = HashSet::new();
    if args.full_text {
        // Only pages already read: searching again for them would run into the forum's limit.
        for earlier in page.saturating_sub(REPEAT_PAGES).max(1)..page {
            let key = search_key(args, query, earlier);
            if let Some(document) = app.forum.searches.peek(&key).await {
                listed.extend(thread_ids(&Html::parse_document(&document)));
            }
        }
    }
    render_search(&document, query, page, args.offset, listed)
}

fn search_key(args: &ForumSearchArgs, query: &str, page: u32) -> String {
    format!(
        "{}|{}|{page}|{}",
        args.full_text,
        args.newest,
        query.to_lowercase()
    )
}

async fn result_page(
    app: &App,
    args: &ForumSearchArgs,
    query: &str,
    page: u32,
) -> Result<Arc<String>> {
    app.forum
        .searches
        .get(&search_key(args, query, page), false, || {
            run_search(app, args, query, page)
        })
        .await
}

/// The threads of every result on a search page.
fn thread_ids(document: &Html) -> Vec<u64> {
    document
        .select(&selector("li.block-row .contentRow-title a"))
        .filter_map(|link| thread_id(link.value().attr("href")?).ok())
        .collect()
}

/// Submits the forum search form as a guest and returns the result page.
async fn run_search(app: &App, args: &ForumSearchArgs, query: &str, page: u32) -> Result<String> {
    let form_page = send(app.http.get(format!("{SITE}/search/"))).await?;
    let cookies: Vec<String> = form_page
        .headers()
        .get_all(SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok()?.split(';').next().map(str::to_string))
        .collect();
    let token = csrf_token(&body(form_page).await?)?;

    let mut form = vec![
        ("keywords".to_string(), query.to_string()),
        ("_xfToken".to_string(), token),
        (
            "order".to_string(),
            if args.newest { "date" } else { "relevance" }.to_string(),
        ),
    ];
    if !args.full_text {
        form.push(("c[title_only]".to_string(), "1".to_string()));
    }
    for (index, section) in SECTIONS.iter().enumerate() {
        form.push((format!("c[nodes][{index}]"), section.to_string()));
    }
    // The answer redirects to the result page, which the client follows.
    let results = send(
        app.http
            .post(format!("{SITE}/search/search"))
            .header(COOKIE, cookies.join("; "))
            .form(&form),
    )
    .await?;
    let document = if page == 1 {
        body(results).await?
    } else {
        let mut url = results.url().clone();
        url.query_pairs_mut().append_pair("page", &page.to_string());
        body(send(app.http.get(url)).await?).await?
    };
    // An error here keeps the refusal out of the cache, where it would read as "no results".
    // Result rows may quote that sentence, a refusal has none.
    if document.contains("You must wait at least") && !document.contains("contentRow-title") {
        bail!("the forum is limiting searches, try again in a minute");
    }
    Ok(document)
}

pub async fn thread(app: &App, args: &ForumThreadArgs) -> Result<String> {
    check_text("thread", &args.thread, r#"{"thread": "3045892"}"#)?;
    let id = thread_id(&args.thread)?;
    // A link to one post opens the page it is on, unless a page is asked for.
    let post = post_id(&args.thread).filter(|_| args.page.is_none());
    let page = page_number(args.page)?;
    let key = match post {
        Some(post) => format!("{id}|post {post}"),
        None => format!("{id}|{page}"),
    };
    let document = app
        .forum
        .threads
        .get(&key, false, || async move {
            if let Some(post) = post {
                let url = format!("{SITE}/threads/{id}/post-{post}");
                return body(send(app.http.get(url)).await?).await;
            }
            // The id alone redirects to the canonical address; the page suffix needs that one.
            let first = send(app.http.get(format!("{SITE}/threads/{id}/"))).await?;
            if page == 1 {
                return body(first).await;
            }
            let url = format!("{}page-{page}", first.url());
            body(send(app.http.get(url)).await?).await
        })
        .await?;
    let asked = post.is_none().then_some(page);
    render_thread(&document, id, asked, post, args.offset)
}

async fn send(request: reqwest::RequestBuilder) -> Result<reqwest::Response> {
    let response = request
        .send()
        .await
        .map_err(|e| anyhow!("forum request failed: {}", e.without_url()))?;
    let status = response.status();
    if status == StatusCode::NOT_FOUND {
        bail!("no such forum thread or page");
    }
    if !status.is_success() {
        if status == StatusCode::SERVICE_UNAVAILABLE
            && body(response).await?.contains("Maintenance")
        {
            bail!(
                "hypixel.net is under maintenance, try the forum later (the wiki tools still work)"
            );
        }
        bail!("forum returned {status} (it may be limiting automated requests, try later)");
    }
    Ok(response)
}

async fn body(response: reqwest::Response) -> Result<String> {
    response
        .text()
        .await
        .map_err(|e| anyhow!("cannot read forum page: {}", e.without_url()))
}

fn page_number(page: Option<u32>) -> Result<u32> {
    let page = page.unwrap_or(1);
    if !(1..=MAX_PAGE).contains(&page) {
        bail!("page must be between 1 and {MAX_PAGE}");
    }
    Ok(page)
}

fn csrf_token(document: &str) -> Result<String> {
    Html::parse_document(document)
        .select(&selector("html"))
        .find_map(|e| e.value().attr("data-csrf").map(str::to_string))
        .context("forum search form has no token")
}

/// Accepts `123`, `title.123` or a thread link; only the number is used to build the address.
fn thread_id(input: &str) -> Result<u64> {
    let input = input.trim();
    let rest = input.split_once("threads/").map_or(input, |(_, rest)| rest);
    let segment = rest.split(['/', '?', '#']).next().unwrap_or_default();
    segment
        .rsplit('.')
        .next()
        .and_then(|digits| digits.parse().ok())
        .with_context(|| format!("'{input}' is not a thread id or link"))
}

/// The post a link such as `.../post-42` points to.
fn post_id(input: &str) -> Option<u64> {
    // A whole segment only: thread titles in links may contain "post-1" ("compost-1-guide").
    input
        .split(['/', '#', '?'])
        .skip(1)
        .find_map(|segment| segment.strip_prefix("post-")?.parse().ok())
}

/// The number of the page shown and of the last page. The site answers a page past the end with
/// another one, so the request says nothing about what came back.
fn page_numbers(document: &Html) -> (u32, u32) {
    let number = |css: &str| {
        document
            .select(&selector(css))
            .filter_map(|a| text_of(a).parse::<u32>().ok())
            .max()
    };
    let current = number(".pageNav-main li.pageNav-page--current a").unwrap_or(1);
    let last = number(".pageNav-main li.pageNav-page a").unwrap_or(1);
    (current, last.max(current))
}

fn selector(css: &str) -> Selector {
    Selector::parse(css).expect("constant CSS selector is valid")
}

fn text_of(element: ElementRef) -> String {
    element
        .text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// `2026-11-15T01:47:29-0500` of the first `<time>` below `element`, shortened to the date.
fn date_of(element: ElementRef) -> String {
    element
        .select(&selector("time"))
        .find_map(|t| t.value().attr("datetime"))
        .and_then(|d| d.get(..10))
        .unwrap_or("?")
        .to_string()
}

/// `listed` holds the threads of earlier pages, which are not repeated.
fn render_search(
    document: &str,
    query: &str,
    page: u32,
    offset: usize,
    listed: HashSet<u64>,
) -> Result<String> {
    let document = Html::parse_document(document);
    let (current, last) = page_numbers(&document);
    if current != page {
        bail!("there is no page {page} of these results, the last is {last}");
    }
    let (title, snippet) = (
        selector(".contentRow-title a"),
        selector(".contentRow-snippet"),
    );
    // Full text search lists every matching post: keep the first of each thread.
    let repeats_possible = !listed.is_empty();
    let mut threads = listed;
    let rows: Vec<String> = document
        .select(&selector("li.block-row"))
        .filter_map(|row| {
            let link = row.select(&title).next()?;
            let href = link.value().attr("href")?;
            let id = thread_id(href).ok()?;
            if !threads.insert(id) {
                return None;
            }
            // Full text search finds single posts: give the link that opens the right page.
            let id = match post_id(href) {
                Some(post) => format!("{id}/post-{post}"),
                None => id.to_string(),
            };
            let snippet: String = row
                .select(&snippet)
                .next()
                .map(text_of)
                .unwrap_or_default()
                .chars()
                .take(SNIPPET_CHARS)
                .collect();
            Some(format!(
                "[{id}] {} ({}) — {snippet}",
                text_of(link),
                date_of(row)
            ))
        })
        .collect();
    let more = document
        .select(&selector("a.pageNav-jump--next"))
        .next()
        .is_some();
    let mut lines = if !rows.is_empty() {
        vec![format!(
            "forum results for '{query}', page {page}. Read one with forum_thread(thread=id)"
        )]
    } else if repeats_possible && !thread_ids(&document).is_empty() {
        vec![format!(
            "page {page} of '{query}' only repeats threads of earlier pages"
        )]
    } else {
        return Ok(format!(
            "no forum results for '{query}' on page {page} (try fewer words or full_text=true)"
        ));
    };
    paged(&mut lines, &rows, offset, rows.len());
    if more {
        lines.push(format!("more results: page={}", page + 1));
    }
    Ok(finish(lines))
}

/// `asked` is the page requested by number, `post` the post to start at.
fn render_thread(
    document: &str,
    id: u64,
    asked: Option<u32>,
    post: Option<u64>,
    offset: usize,
) -> Result<String> {
    let document = Html::parse_document(document);
    let title = document
        .select(&selector("h1.p-title-value"))
        .next()
        .map(text_of)
        .context("this does not look like a forum thread page")?;
    let (content, quote) = (
        selector(".message-body .bbWrapper"),
        selector("blockquote.bbCodeBlock--quote"),
    );
    let (current, pages) = page_numbers(&document);
    if let Some(asked) = asked
        && asked != current
    {
        bail!("this thread has no page {asked}, the last is {pages}");
    }
    let wanted = post.map(|p| format!("post-{p}"));
    let mut start = 0;
    let mut rows = Vec::new();
    for article in document.select(&selector("article.message--post")) {
        if wanted.is_some() && article.value().attr("data-content") == wanted.as_deref() {
            start = rows.len();
        }
        let Some(content) = article.select(&content).next() else {
            continue;
        };
        // Quotes repeat earlier posts: keep only who was quoted.
        let mut markup = content.inner_html();
        for quoted in content.select(&quote) {
            let who = quoted.value().attr("data-quote").unwrap_or("someone");
            let marker = format!("<p>[quotes {}]</p>", who.replace(['<', '>', '&'], ""));
            markup = markup.replace(&quoted.html(), &marker);
        }
        rows.push(format!(
            "--- {} ({})",
            article.value().attr("data-author").unwrap_or("?"),
            date_of(article)
        ));
        rows.extend(html::to_text(&markup).lines().flat_map(wrap));
    }
    if rows.is_empty() {
        bail!("no posts on page {current} of this thread");
    }
    let mut lines = vec![format!(
        "{title} | {SITE}/threads/{id}/ | page {current} of {pages}"
    )];
    // An explicit offset continues a cut-off answer; otherwise start at the linked post.
    let offset = if offset > 0 { offset } else { start };
    paged(&mut lines, &rows, offset, rows.len());
    Ok(finish(lines))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_thread_ids_from_links_and_numbers() {
        assert_eq!(thread_id("6161002").unwrap(), 6161002);
        assert_eq!(
            thread_id("/threads/list-of-1-82.6161002/post-42000877").unwrap(),
            6161002
        );
        assert_eq!(
            thread_id("https://hypixel.net/threads/6161002/page-2").unwrap(),
            6161002
        );
        assert!(thread_id("https://example.com/x").is_err());
        assert_eq!(post_id("6161002/post-42"), Some(42));
        assert_eq!(post_id("/threads/compost-1-guide.123/"), None);
        assert_eq!(post_id("/threads/post-2024-update.5/"), None);
        assert_eq!(thread_id("6161002/post-42").ok(), Some(6161002));
    }

    #[test]
    fn lists_search_results() {
        let page = r#"<ol><li class="block-row"><h3 class="contentRow-title">
            <a href="/threads/lily-pads.42/">Lily Pad farming</a></h3>
            <div class="contentRow-snippet">Where   is best?</div>
            <time datetime="2026-11-15T01:47:29-0500">Nov</time></li></ol>"#;
        let out = render_search(page, "lily", 1, 0, HashSet::new()).unwrap();
        assert!(render_search(page, "lily", 3, 0, HashSet::new()).is_err());
        let repeated = render_search(page, "lily", 1, 0, HashSet::from([42])).unwrap();
        assert_eq!(
            repeated,
            "page 1 of 'lily' only repeats threads of earlier pages"
        );
        assert_eq!(
            out.lines().nth(1),
            Some("[42] Lily Pad farming (2026-11-15) — Where is best?")
        );
    }

    #[test]
    fn shows_posts_without_repeating_quotes() {
        let page = r#"<h1 class="p-title-value">Obsidian</h1>
            <article class="message message--post" data-author="Ann"><time datetime="2026-01-02T00:00:00-0500"></time>
            <div class="message-body"><div class="bbWrapper"><blockquote class="bbCodeBlock bbCodeBlock--quote" data-quote="Bob"><div>old text</div></blockquote>Use the End.<br>Really.</div></div></article>"#;
        let out = render_thread(page, 7, Some(1), None, 0).unwrap();
        assert!(render_thread(page, 7, Some(5), None, 0).is_err());
        assert_eq!(
            out,
            "Obsidian | https://hypixel.net/threads/7/ | page 1 of 1\n--- Ann (2026-01-02)\n[quotes Bob]\nUse the End.\nReally."
        );
    }
}
