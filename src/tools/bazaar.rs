//! Bazaar prices and order books.

use std::collections::HashMap;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::{
    App,
    args::{BazaarArgs, check_text, limit},
    format::{finish, matches, num, paged, squash, title},
    inventory::enchant_name,
    tools::slang::{self, Market},
};

const DEFAULT_DEPTH: usize = 10;
/// The most levels per side the API lists.
const MAX_DEPTH: usize = 30;

pub async fn run(app: &App, args: &BazaarArgs) -> Result<String> {
    check_text("query", &args.query, r#"{"query": "enchanted diamond"}"#)?;
    if let Some(depth) = args.depth
        && !(1..=MAX_DEPTH).contains(&depth)
    {
        bail!("depth must be from 1 to {MAX_DEPTH}");
    }
    for (name, price) in [("min_sell", args.min_sell), ("max_buy", args.max_buy)] {
        if let Some(price) = price
            && !(price.is_finite() && price > 0.0)
        {
            bail!("{name} must be a positive price per item");
        }
    }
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

/// The products whose id or name matches `query`.
fn matching<'a>(
    products: &'a Map<String, Value>,
    names: &HashMap<&str, String>,
    query: &str,
) -> Vec<Product<'a>> {
    products
        .iter()
        .map(|(id, data)| Product {
            id,
            name: names
                .get(id.as_str())
                .map_or_else(|| product_name(id), |n| n.to_string()),
            data,
        })
        .filter(|p| matches(p.id, query) || matches(&p.name, query))
        .collect()
}

/// Whether `query` names a bazaar product, as `bazaar` matches them.
pub fn names_product(
    products: &Map<String, Value>,
    names: &HashMap<&str, String>,
    query: &str,
) -> bool {
    !matching(products, names, query).is_empty()
}

/// The product `query` names exactly: the one whose id is `query`, else the only one whose name is.
/// A name shared by several products names none of them.
fn exact<'a, 'p>(found: &'p [Product<'a>], query: &str) -> Option<&'p Product<'a>> {
    let wanted = squash(query);
    let by_id: Vec<&Product> = found.iter().filter(|p| squash(p.id) == wanted).collect();
    if let [product] = by_id.as_slice() {
        return Some(product);
    }
    let by_name: Vec<&Product> = found.iter().filter(|p| squash(&p.name) == wanted).collect();
    match by_name.as_slice() {
        [product] => Some(product),
        _ => None,
    }
}

/// The product a watch means by `query`: the exact id or name, or the only match.
pub fn watched_product(
    products: &Map<String, Value>,
    names: &HashMap<&str, String>,
    query: &str,
) -> Result<String> {
    let found = matching(products, names, query);
    if let Some(product) = exact(&found, query) {
        return Ok(product.id.to_string());
    }
    match found.as_slice() {
        [product] => Ok(product.id.to_string()),
        [] => bail!("no bazaar product matches '{query}'"),
        many => bail!(
            "{} bazaar products match '{query}', name one exactly: {}",
            many.len(),
            many.iter()
                .map(|p| p.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// `None` when no product matches.
fn render(
    products: &Map<String, Value>,
    names: &HashMap<&str, String>,
    query: &str,
    args: &BazaarArgs,
) -> Option<String> {
    let mut found = matching(products, names, query);
    if found.is_empty() {
        return None;
    }
    // The exact product first, then the most traded.
    let exact_id = exact(&found, query).map(|p| p.id);
    found.sort_by_key(|p| {
        let volume = p.data["quick_status"]["sellMovingWeek"]
            .as_u64()
            .unwrap_or(0);
        (Some(p.id) != exact_id, std::cmp::Reverse(volume))
    });
    // The order book is shown for one product: the only match, or the exact one.
    let single = found.len() == 1 || exact_id.is_some();
    if !single && asks_book(args) {
        return Some(format!(
            "{} matches: min_sell, max_buy and depth need one product, name it exactly",
            found.len()
        ));
    }

    let mut lines = vec![format!(
        "{} match(es). name [id] instabuy / instasell, spread, weekly buy / sell volume",
        found.len()
    )];
    let rows: Vec<String> = found.iter().map(row).collect();
    paged(&mut lines, &rows, args.offset, limit(args.limit, 10));
    if single {
        lines.extend(order_book(&found[0], args));
    }
    Some(finish(lines))
}

fn asks_book(args: &BazaarArgs) -> bool {
    args.depth.is_some() || args.min_sell.is_some() || args.max_buy.is_some()
}

/// The two ways to trade instantly. Each fills one side of the order book.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub enum Side {
    /// Instasell fills buy orders, the highest price first.
    InstaSell,
    /// Instabuy takes sell offers, the lowest price first.
    InstaBuy,
}

impl Side {
    /// The key of the side in a product. `sell_summary` holds the buy orders an instant sell fills,
    /// and `buy_summary` the sell offers an instant buy takes.
    fn summary(self) -> &'static str {
        match self {
            Side::InstaSell => "sell_summary",
            Side::InstaBuy => "buy_summary",
        }
    }

    /// Whether a level at `price` trades at `threshold` or better for the seller or the buyer.
    fn reaches(self, price: f64, threshold: f64) -> bool {
        match self {
            Side::InstaSell => price >= threshold,
            Side::InstaBuy => price <= threshold,
        }
    }
}

/// One price level of an order book side.
struct Level {
    price: f64,
    amount: u64,
    orders: u64,
}

/// The levels of one side, best price first as the API lists them.
fn levels(data: &Value, side: Side) -> Vec<Level> {
    data[side.summary()]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|level| {
            Some(Level {
                price: level["pricePerUnit"].as_f64()?,
                amount: level["amount"].as_u64().unwrap_or(0),
                orders: level["orders"].as_u64().unwrap_or(0),
            })
        })
        .collect()
}

/// What a threshold price reaches on one side of a product's order book.
pub struct Liquidity {
    /// The best price of the side, `None` when the side is empty.
    pub best: Option<f64>,
    /// Items in the listed levels that reach the threshold.
    pub items: u64,
    /// Whether every listed level reaches the threshold. The API lists a limited depth, so more
    /// items may be deeper in the book.
    pub all_levels: bool,
}

/// Liquidity of one side of a product, as in the bazaar response, at `threshold`. A response
/// without that side is an error, not an empty book: an empty side is a list with no levels.
pub fn liquidity(product: &Value, side: Side, threshold: f64) -> Result<Liquidity> {
    if !product[side.summary()].is_array() {
        bail!("bazaar response has no {} for this product", side.summary());
    }
    let levels = levels(product, side);
    let reaching: Vec<&Level> = levels
        .iter()
        .filter(|level| side.reaches(level.price, threshold))
        .collect();
    Ok(Liquidity {
        best: levels.first().map(|level| level.price),
        items: reaching.iter().map(|level| level.amount).sum(),
        all_levels: !levels.is_empty() && reaching.len() == levels.len(),
    })
}

/// Both sides of the order book of one product, with the thresholds asked for.
fn order_book(product: &Product, args: &BazaarArgs) -> Vec<String> {
    let depth = args.depth.unwrap_or(DEFAULT_DEPTH);
    let status = &product.data["quick_status"];
    let sell = levels(product.data, Side::InstaSell);
    let buy = levels(product.data, Side::InstaBuy);
    let best = |levels: &[Level]| {
        levels
            .first()
            .map_or("-".to_string(), |level| format!("{:.1}", level.price))
    };
    let mut lines = vec![format!(
        "{} [{}] instabuy {} / instasell {}",
        product.name,
        product.id,
        best(&buy),
        best(&sell)
    )];
    lines.extend(side_lines(
        "buy orders (instasell fills these)",
        status["sellVolume"].as_u64().unwrap_or(0),
        status["sellOrders"].as_u64().unwrap_or(0),
        &sell,
        depth,
    ));
    lines.extend(side_lines(
        "sell offers (instabuy takes these)",
        status["buyVolume"].as_u64().unwrap_or(0),
        status["buyOrders"].as_u64().unwrap_or(0),
        &buy,
        depth,
    ));
    if let Some(min_sell) = args.min_sell {
        let label = format!("instasell at {min_sell:.1} or more");
        lines.push(match liquidity(product.data, Side::InstaSell, min_sell) {
            Ok(reach) => reach_line(&label, &reach),
            Err(error) => format!("{label}: {error:#}"),
        });
    }
    if let Some(max_buy) = args.max_buy {
        let label = format!("instabuy at {max_buy:.1} or less");
        lines.push(match liquidity(product.data, Side::InstaBuy, max_buy) {
            Ok(reach) => reach_line(&label, &reach),
            Err(error) => format!("{label}: {error:#}"),
        });
    }
    lines
}

/// The side's totals from the quick status, then its first `depth` levels with running totals.
fn side_lines(title: &str, items: u64, orders: u64, levels: &[Level], depth: usize) -> Vec<String> {
    let mut lines = vec![format!("{title}: {items} items in {orders} orders")];
    if levels.is_empty() {
        lines.push("  none listed".to_string());
    }
    let mut total = 0;
    for level in levels.iter().take(depth) {
        total += level.amount;
        lines.push(format!(
            "  {} at {:.1} | {} order{} | total {total}",
            level.amount,
            level.price,
            level.orders,
            if level.orders == 1 { "" } else { "s" }
        ));
    }
    lines
}

fn reach_line(label: &str, liquidity: &Liquidity) -> String {
    let best = liquidity
        .best
        .map_or("-".to_string(), |price| format!("{price:.1}"));
    let mut line = format!("{label}: {} items, best {best}", liquidity.items);
    if liquidity.all_levels {
        line.push_str(" (all listed levels qualify, the real amount may be larger)");
    }
    line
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

    fn args(query: &str) -> BazaarArgs {
        BazaarArgs {
            query: query.into(),
            depth: None,
            min_sell: None,
            max_buy: None,
            limit: None,
            offset: 0,
            force: false,
        }
    }

    fn diamond() -> Value {
        json!({
            "quick_status": {
                "buyMovingWeek": 5000, "sellMovingWeek": 10,
                "sellVolume": 60, "sellOrders": 2, "buyVolume": 300, "buyOrders": 3
            },
            "buy_summary": [
                {"amount": 100, "pricePerUnit": 1100.0, "orders": 1},
                {"amount": 200, "pricePerUnit": 1200.5, "orders": 2}
            ],
            "sell_summary": [
                {"amount": 10, "pricePerUnit": 1000.0, "orders": 1},
                {"amount": 50, "pricePerUnit": 950.0, "orders": 1}
            ]
        })
    }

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
        let products = data["products"].as_object().unwrap();
        let out = render(
            products,
            &HashMap::new(),
            "enchanted diamond",
            &args("enchanted diamond"),
        )
        .unwrap();
        let first = out.lines().nth(1).unwrap();
        assert_eq!(
            first,
            "Enchanted Diamond [ENCHANTED_DIAMOND] 1.1k / 1k, spread 100 (10.0%), week 5k / 10"
        );
    }

    #[test]
    fn single_product_shows_both_sides_with_totals() {
        let data = json!({"products": {"ENCHANTED_DIAMOND": diamond()}});
        let products = data["products"].as_object().unwrap();
        let out = render(
            products,
            &HashMap::new(),
            "enchanted diamond",
            &args("enchanted diamond"),
        )
        .unwrap();
        assert!(
            out.contains("ENCHANTED_DIAMOND] instabuy 1100.0 / instasell 1000.0"),
            "{out}"
        );
        assert!(
            out.contains("buy orders (instasell fills these): 60 items in 2 orders"),
            "{out}"
        );
        assert!(out.contains("  10 at 1000.0 | 1 order | total 10"), "{out}");
        assert!(out.contains("  50 at 950.0 | 1 order | total 60"), "{out}");
        assert!(
            out.contains("sell offers (instabuy takes these): 300 items in 3 orders"),
            "{out}"
        );
        assert!(
            out.contains("  200 at 1200.5 | 2 orders | total 300"),
            "{out}"
        );
    }

    #[test]
    fn thresholds_count_items_on_the_right_side() {
        let mut query = args("enchanted diamond");
        query.min_sell = Some(960.0);
        query.max_buy = Some(1150.0);
        let data = json!({"products": {"ENCHANTED_DIAMOND": diamond()}});
        let products = data["products"].as_object().unwrap();
        let out = render(products, &HashMap::new(), "enchanted diamond", &query).unwrap();
        assert!(
            out.contains("instasell at 960.0 or more: 10 items, best 1000.0\n"),
            "{out}"
        );
        assert!(
            out.ends_with("instabuy at 1150.0 or less: 100 items, best 1100.0"),
            "{out}"
        );
        query.min_sell = Some(940.0);
        let out = render(products, &HashMap::new(), "enchanted diamond", &query).unwrap();
        assert!(
            out.contains("instasell at 940.0 or more: 60 items, best 1000.0 (all listed levels qualify, the real amount may be larger)"),
            "{out}"
        );
    }

    #[test]
    fn liquidity_reads_each_side_from_its_own_levels() {
        let sell = liquidity(&diamond(), Side::InstaSell, 1000.0).unwrap();
        assert_eq!(
            (sell.best, sell.items, sell.all_levels),
            (Some(1000.0), 10, false)
        );
        let buy = liquidity(&diamond(), Side::InstaBuy, 1200.5).unwrap();
        assert_eq!(
            (buy.best, buy.items, buy.all_levels),
            (Some(1100.0), 300, true)
        );
        assert!(liquidity(&json!({}), Side::InstaBuy, 1.0).is_err());
        let empty = liquidity(&json!({"buy_summary": []}), Side::InstaBuy, 1.0).unwrap();
        assert_eq!(
            (empty.best, empty.items, empty.all_levels),
            (None, 0, false)
        );
    }

    #[test]
    fn unique_exact_id_wins_over_a_name_another_product_has() {
        let data = json!({"products": {
            "ENCHANTED_MELON": diamond(),
            "MELON": diamond()
        }});
        let products = data["products"].as_object().unwrap();
        let names = HashMap::from([("MELON", "Enchanted Melon".to_string())]);
        assert_eq!(
            watched_product(products, &names, "ENCHANTED_MELON").unwrap(),
            "ENCHANTED_MELON"
        );
        let mut query = args("ENCHANTED_MELON");
        query.depth = Some(5);
        let out = render(products, &names, "ENCHANTED_MELON", &query).unwrap();
        assert!(!out.starts_with("2 matches"), "{out}");
        assert!(out.contains("buy orders"), "{out}");
    }

    #[test]
    fn several_products_reject_book_arguments() {
        let data = json!({"products": {
            "ENCHANTED_DIAMOND": diamond(),
            "ENCHANTED_DIAMOND_BLOCK": diamond()
        }});
        let products = data["products"].as_object().unwrap();
        let mut query = args("diamond");
        query.depth = Some(5);
        let out = render(products, &HashMap::new(), "diamond", &query).unwrap();
        assert!(
            out.starts_with("2 matches: min_sell, max_buy and depth need one product"),
            "{out}"
        );
    }
}
