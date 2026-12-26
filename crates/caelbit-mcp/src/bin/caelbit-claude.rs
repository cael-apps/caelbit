//! caelbit-claude – the small helper program the Claude desktop app starts to reach CaelBit.
//!
//! It has no window. Claude starts it, sends it messages on its input and reads the answers from
//! its output. The work is in `caelbit_mcp::helper`.

use caelbit_mcp::helper;
use std::path::PathBuf;

const HELP: &str = "caelbit-claude: lets the Claude desktop app use a running CaelBit.

Claude starts this program itself; there is nothing to run by hand.
It passes Claude's requests to the CaelBit that is open on this PC. In CaelBit, click Settings
and turn on \"Let Claude use CaelBit\".

Options:
  --settings <file>   CaelBit's settings file, if it isn't in the usual place
  --version           print the version
  --help              print this text";

fn main() {
    let mut settings: Option<PathBuf> = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--settings" => match args.next() {
                Some(path) => settings = Some(PathBuf::from(path)),
                None => {
                    eprintln!("error: caelbit-claude: --settings needs a file name");
                    std::process::exit(2);
                }
            },
            "--version" | "-V" => {
                println!("caelbit-claude {}", env!("CARGO_PKG_VERSION"));
                return;
            }
            "--help" | "-h" => {
                println!("{HELP}");
                return;
            }
            other => {
                eprintln!("error: caelbit-claude: unknown option {other}\n\n{HELP}");
                std::process::exit(2);
            }
        }
    }
    let Some(settings) = settings.or_else(helper::default_settings_path) else {
        eprintln!("error: caelbit-claude: couldn't work out where CaelBit keeps its settings; pass --settings <file>");
        std::process::exit(1);
    };
    // notes go to the error output: the normal output is for Claude's messages only
    eprintln!(
        "caelbit-claude {}: Claude starts this helper by itself; there is nothing to run by hand.",
        env!("CARGO_PKG_VERSION")
    );
    eprintln!(
        "Waiting for Claude's messages (CaelBit's settings: {}).",
        settings.display()
    );
    helper::run(settings, std::io::stdin().lock(), std::io::stdout());
}
