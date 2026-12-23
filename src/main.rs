//! Kuvert: mail for the COSMIC desktop.

mod app;
mod art;
mod cmd;
mod dialogs;
mod filed;
mod history;
mod icons;
mod login;
mod loose;
mod notify;
mod palette;
mod panel;
mod post;
mod reader;
mod seek;
mod spelling;
mod style;
mod view;
mod write;

use std::process::ExitCode;

use cosmic::iced::{Limits, Size};
use kuvert_core::{files, paper, tr};

use app::{App, Flags};

fn main() -> ExitCode {
    // Before anything else is begun: this one only reads a file
    if std::env::args().nth(1).is_some_and(|a| a == paper::APART) {
        return paper::be_apart();
    }
    kuvert_core::safely::else_stop();
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("kuvert: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Whether there is one that has its name on the bus.
fn is_running() -> bool {
    let ask = async {
        let c = zbus::Connection::session().await?;
        let name = <App as cosmic::Application>::APP_ID.try_into()?;
        zbus::Result::Ok(zbus::fdo::DBusProxy::new(&c).await?.name_has_owner(name).await?)
    };
    let r = tokio::runtime::Builder::new_current_thread().enable_all().build();
    r.is_ok_and(|r| r.block_on(ask).unwrap_or(false))
}

fn run() -> cosmic::iced::Result {
    let mut flags = Flags::default();
    for a in std::env::args().skip(1) {
        match a.as_str() {
            "--help" | "-h" => {
                println!(
                    "{}",
                    tr(
                        "Användning: kuvert [mailto:ADRESS | MEJL.eml]\n\nÄr Kuvert redan igång används det fönstret.\n\n  --background  hämta mejl utan att visa något fönster\n  --quit        avsluta det Kuvert som är igång",
                        "Usage: kuvert [mailto:ADDRESS | MESSAGE.eml]\n\nIf Kuvert is running already, that window is used.\n\n  --background  get mail without showing a window\n  --quit        end the Kuvert that is running"
                    )
                );
                return Ok(());
            }
            "--version" | "-V" => {
                println!("kuvert {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            "--background" => flags.hidden = true,
            // Heard by the one that runs; without one there is nothing to do
            "--quit" if !is_running() => return Ok(()),
            "--quit" => (flags.hidden, flags.args) = (true, vec![app::QUIT.into()]),
            _ if a.to_lowercase().starts_with("mailto:") => flags.args = vec![a],
            _ if files::link(&a).is_some() => flags.args.extend(files::link(&a)),
            _ => eprintln!("kuvert: {a}?"),
        }
    }
    let (width, height) = app::SIZE;
    let (least_width, least_height) = app::LEAST;
    let settings = cosmic::app::Settings::default()
        .size(Size::new(width, height))
        .size_limits(Limits::NONE.min_width(least_width).min_height(least_height))
        .no_main_window(flags.hidden)
        // A message may still be on its way out
        .exit_on_close(false);
    cosmic::app::run_single_instance::<App>(settings, flags)
}
