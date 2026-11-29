use anyhow::{Result, bail};

use crate::{App, args::SectionArgs};

pub async fn run(_app: &App, _args: &SectionArgs) -> Result<String> {
    bail!("the inventory tool is not implemented yet")
}
