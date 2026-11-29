use anyhow::{Result, bail};

use crate::{App, args::SectionArgs};

pub async fn run(_app: &App, _args: &SectionArgs) -> Result<String> {
    bail!("the gear tool is not implemented yet")
}
