//! Bazaar prices.

use std::collections::HashMap;

use anyhow::{Context, Result, bail};
use serde_json::{Map, Value};

use crate::{
    App,
    args::{SearchArgs, check_text, limit},
    format::{finish, matches, num, paged, squash, title},
    inventory::enchant_name,
    tools::slang::{self, Market},
};

pub async fn run(app: &App, args: &SearchArgs) -> Result<String> {
    check_text("query", &args.query, r#"{"query": "enchanted diamond"}"#)?;
    let data = app.hypixel.bazaar(args.force).await?;
    let items = app.hypixel.items(false).await?;
    if squash(&args.query).is_empty() {
        bail!("query must not be empty");
    }
    let products = data["products"]
        .as_object()
        .context("bazaar response has no products")?;
    let names = super::item::names(&items);
    slang::search(app, Market::Bazaar, &args.query, |query| {
        render(products, &names, query, args)
    })
    .await
}

struct Product<'a> {
    id: &'a str,
    name: String,
    data: &'a Value,
}

/// `None` when no product matches.
fn render(
    products: &Map<String, Value>,
    names: &HashMap<&str, String>,
    query: &str,
    args: &SearchArgs,
) -> Option<String> {
    let mut found: Vec<Product> = products
        .iter()
        .map(|(id, data)| Product {
            id,
            name: names
                .get(id.as_str())
                .map_or_else(|| product_name(id), |n| n.to_string()),
            data,
        })
        .filter(|p| matches(p.id, query) || matches(&p.name, query))
        .collect();
    if found.is_empty() {
        return None;
    }
    let query = squash(query);
    // Exact matches first, then the most traded.
    found.sort_by_key(|p| {
        let exact = squash(p.id) == query || squash(&p.name) == query;
        let volume = p.data["quick_status"]["sellMovingWeek"]
            .as_u64()
            .unwrap_or(0);
        (!exact, std::cmp::Reverse(volume))
    });

    let mut lines = vec![format!(
        "{} match(es). name [id] instabuy / instasell, spread, weekly buy / sell volume",
        found.len()
    )];
    let rows: Vec<String> = found.iter().map(row).collect();
    paged(&mut lines, &rows, args.offset, limit(args.limit, 10));
    Some(finish(lines))
}

/// A name for a product missing from the item list. Enchanted books are sold by enchantment id,
/// which may differ from the name in game.
fn product_name(id: &str) -> String {
    let book = id
        .strip_prefix("ENCHANTMENT_")
        .and_then(|rest| rest.rsplit_once('_'));
    match book {
        Some((enchantment, level)) => {
            format!("Enchanted Book {} {level}", enchant_name(enchantment))
        }
        None => title(id),
    }
}

fn row(product: &Product) -> String {
    let status = &product.data["quick_status"];
    // `buy_summary` holds the sell offers an instant buy takes, and vice versa.
    let top = |side: &str| product.data[side][0]["pricePerUnit"].as_f64();
    let (buy, sell) = (top("buy_summary"), top("sell_summary"));
    let price = |p: Option<f64>| p.map_or_else(|| "-".to_string(), num);
    let spread = match (buy, sell) {
        (Some(b), Some(s)) if s > 0.0 => {
            format!("{} ({:.1}%)", num(b - s), (b - s) / s * 100.0)
        }
        _ => "-".to_string(),
    };
    let volume = |key: &str| num(status[key].as_f64().unwrap_or(0.0));
    format!(
        "{} [{}] {} / {}, spread {spread}, week {} / {}",
        product.name,
        product.id,
        price(buy),
        price(sell),
        volume("buyMovingWeek"),
        volume("sellMovingWeek"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn shows_instant_prices_with_exact_match_first() {
        let data = json!({"products": {
            "ENCHANTED_DIAMOND_BLOCK": {"quick_status": {"sellMovingWeek": 900}},
            "ENCHANTED_DIAMOND": {
                "quick_status": {"buyMovingWeek": 5000, "sellMovingWeek": 10},
                "buy_summary": [{"pricePerUnit": 1100.0}],
                "sell_summary": [{"pricePerUnit": 1000.0}]
            }
        }});
        let args = SearchArgs {
            query: "enchanted diamond".into(),
            limit: None,
            offset: 0,
            force: false,
        };
        let products = data["products"].as_object().unwrap();
        let out = render(products, &HashMap::new(), "enchanted diamond", &args).unwrap();
        let first = out.lines().nth(1).unwrap();
        assert_eq!(
            first,
            "Enchanted Diamond [ENCHANTED_DIAMOND] 1.1k / 1k, spread 100 (10.0%), week 5k / 10"
        );
    }
}
