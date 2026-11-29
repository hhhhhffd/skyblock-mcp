use anyhow::{Result, bail};

use crate::{App, args::SectionArgs};

pub async fn run(_app: &App, _args: &SectionArgs) -> Result<String> {
    bail!("the collections tool is not implemented yet")
}
