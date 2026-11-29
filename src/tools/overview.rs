use anyhow::{Result, bail};

use crate::{App, args::PlayerArgs};

pub async fn run(_app: &App, _args: &PlayerArgs) -> Result<String> {
    bail!("the overview tool is not implemented yet")
}
