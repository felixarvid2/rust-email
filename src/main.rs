//! Kuvert: mail for the COSMIC desktop.

mod app;
mod art;
mod cmd;
mod dialogs;
mod icons;
mod login;
mod notify;
mod palette;
mod panel;
mod post;
mod reader;
mod style;
mod view;
mod write;

use cosmic::iced::{Limits, Size};
use kuvert_core::tr;

use app::{App, Flags};

fn main() -> cosmic::iced::Result {
    let mut flags = Flags::default();
    for a in std::env::args().skip(1) {
        match a.as_str() {
            "--help" | "-h" => {
                println!(
                    "{}",
                    tr(
                        "Användning: kuvert [mailto:ADRESS]\n\nÄr Kuvert redan igång skrivs mejlet i det fönstret.",
                        "Usage: kuvert [mailto:ADDRESS]\n\nIf Kuvert is running already, the message is written in that window."
                    )
                );
                return Ok(());
            }
            "--version" | "-V" => {
                println!("kuvert {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            _ if a.to_lowercase().starts_with("mailto:") => flags.write = vec![a],
            _ => eprintln!("kuvert: {a}?"),
        }
    }
    let settings = cosmic::app::Settings::default()
        .size(Size::new(1280.0, 820.0))
        .size_limits(Limits::NONE.min_width(420.0).min_height(360.0))
        // A message may still be on its way out
        .exit_on_close(false);
    cosmic::app::run_single_instance::<App>(settings, flags)
}
