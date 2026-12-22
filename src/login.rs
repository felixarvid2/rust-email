//! Logging in: in the user's own browser, so that Kuvert never sees a
//! password. And the way there the first time, as Google and Microsoft want
//! to know which program it is.

use cosmic::Element;
use cosmic::iced::Length;
use cosmic::iced::alignment::{Horizontal, Vertical};
use cosmic::iced::task::Handle;
use cosmic::widget::{button, column, container, row, text, text_input};
use kuvert_core::oauth::{LoggedIn, Login};
use kuvert_core::provider::{self, Provider};
use kuvert_core::{sv, tr};

use crate::app::{App, Message, Task, future, launch};
use crate::art;
use crate::dialogs::Dialog;
use crate::post::{Job, Parcel};
use crate::reader::plate;
use crate::style::{Look, act, alpha, color, gap, mix, quiet, scroll, small, tinted};

#[derive(Debug, Clone)]
pub enum LoginMessage {
    With(Provider),
    /// An account whose login is over.
    Again(i64),
    Id(String),
    Secret(String),
    Page(String),
    Keep,
    Setup(Provider),
    Started(u64, Result<Parcel<Login>, String>),
    Finished(u64, Result<Parcel<LoggedIn>, String>),
    CopyLink,
    Back,
}

#[derive(Default)]
enum Step {
    #[default]
    Choose,
    /// The program has no name at the provider yet.
    Setup(Provider),
    Waiting(Provider, String, Option<Handle>),
}

#[derive(Default)]
pub struct LoginPage {
    /// The account that is to log in again.
    expected: Option<String>,
    step: Step,
    turn: u64,
    id: String,
    secret: String,
    trouble: Option<String>,
}

impl LoginPage {
    pub fn failed(&mut self, e: String) {
        self.step = Step::Choose;
        self.trouble = Some(e);
    }
}

fn say(m: LoginMessage) -> Message {
    Message::Login(m)
}

/// Where the program is given its name.
const GMAIL_API: &str = "https://console.cloud.google.com/apis/library/gmail.googleapis.com";

fn console(p: Provider) -> &'static str {
    match p {
        Provider::Google => "https://console.cloud.google.com/auth/overview/personal",
        Provider::Microsoft => "https://entra.microsoft.com/#view/Microsoft_AAD_RegisteredApps/ApplicationsListBlade",
    }
}

fn steps(p: Provider) -> &'static [&'static str] {
    match (p, sv()) {
        (Provider::Google, true) => &[
            "Öppna Googles sida för eget bruk, med samma Google-konto som du ska läsa här. Bara det kontot kan logga in med id:t.",
            "Välj typen Desktop app, godkänn villkoren och tryck Continue.",
            "Klistra in Client ID och Client secret nedan innan du stänger Googles ruta. Hemligheten visas bara en gång.",
            "Slå på Gmail API i samma projekt.",
        ],
        (Provider::Google, false) => &[
            "Open Google's page for personal use, with the Google account you are going to read here. Only that account can log in with the ID.",
            "Choose the type Desktop app, agree to the terms and press Continue.",
            "Paste the client ID and client secret below before you close Google's dialog. The secret is shown only once.",
            "Turn on the Gmail API in the same project.",
        ],
        (Provider::Microsoft, true) => &[
            "Välj New registration, och konton av alla slag (även personliga).",
            "Under Authentication: lägg till plattformen Mobile and desktop applications med adressen http://localhost, och tillåt public client flows.",
            "Klistra in Application (client) ID här.",
            "I Outlook.com: Inställningar > E-post > Vidarebefordran och IMAP > låt enheter och appar använda IMAP.",
        ],
        (Provider::Microsoft, false) => &[
            "Choose New registration, and accounts of every kind (personal ones too).",
            "Under Authentication: add the platform Mobile and desktop applications with the address http://localhost, and allow public client flows.",
            "Paste the Application (client) ID here.",
            "In Outlook.com: Settings > Mail > Forwarding and IMAP > let devices and apps use IMAP.",
        ],
    }
}

impl App {
    fn log_in(&mut self, p: Provider, hint: Option<String>) -> Task {
        let client = p.client(&self.config);
        let id = self.id();
        let other = hint.as_ref().is_some_and(|h| self.config.no_smtp.contains(h));
        let Some(l) = &mut self.login else { return Task::none() };
        l.trouble = None;
        l.expected.clone_from(&hint);
        let Some(client) = client else {
            l.step = Step::Setup(p);
            return Task::none();
        };
        l.turn = id;
        l.step = Step::Waiting(p, String::new(), None);
        future(async move {
            let r = Login::start(p, client, hint.as_deref(), other).await;
            say(LoginMessage::Started(id, r.map(Parcel::new)))
        })
    }

    pub fn login_update(&mut self, m: LoginMessage) -> Task {
        if let LoginMessage::Again(id) = m {
            let Some(a) = self.account_of(id).cloned() else { return Task::none() };
            self.login = Some(LoginPage::default());
            let shown = self.ask(Dialog::Login);
            return Task::batch([shown, self.log_in(a.provider, Some(a.email))]);
        }
        let mut shown = Task::none();
        if let LoginMessage::Setup(_) = m
            && self.login.is_none()
        {
            self.login = Some(LoginPage::default());
            shown = self.ask(Dialog::Login);
        }
        let Some(l) = &mut self.login else { return Task::none() };
        match m {
            LoginMessage::With(p) => self.log_in(p, None),
            LoginMessage::Setup(p) => {
                let c = if p == Provider::Google { &self.config.oauth.google } else { &self.config.oauth.microsoft };
                (l.id, l.secret, l.step, l.trouble) = (c.client_id.clone(), c.client_secret.clone(), Step::Setup(p), None);
                shown
            }
            LoginMessage::Id(s) => {
                l.id = s;
                Task::none()
            }
            LoginMessage::Secret(s) => {
                l.secret = s;
                Task::none()
            }
            LoginMessage::Page(u) => match launch(&u) {
                Ok(()) => Task::none(),
                Err(e) => self.say(e),
            },
            LoginMessage::Keep => {
                let Step::Setup(p) = l.step else { return Task::none() };
                let (id, secret) = (l.id.trim().to_string(), l.secret.trim().to_string());
                if !provider::looks_like_id(p, &id) {
                    l.trouble = Some(tr("Det där ser inte ut som ett klient-id.", "That does not look like a client ID.").into());
                    return Task::none();
                }
                let c = if p == Provider::Google { &mut self.config.oauth.google } else { &mut self.config.oauth.microsoft };
                (c.client_id, c.client_secret) = (id, if p == Provider::Google { secret } else { String::new() });
                let t = self.save_config();
                Task::batch([t, self.log_in(p, None)])
            }
            LoginMessage::Started(turn, r) => {
                if l.turn != turn {
                    return Task::none();
                }
                let login = match r {
                    Ok(p) => p.open(),
                    Err(e) => {
                        l.failed(e);
                        return Task::none();
                    }
                };
                let (Some(login), Step::Waiting(_, url, handle)) = (login, &mut l.step) else { return Task::none() };
                url.clone_from(&login.url);
                let opened = launch(&login.url);
                let (wait, h) = future(async move { say(LoginMessage::Finished(turn, login.finish().await.map(Parcel::new))) }).abortable();
                // Ends with the page: nobody waits for an answer any more
                *handle = Some(h.abort_on_drop());
                match opened {
                    Ok(()) => wait,
                    Err(e) => Task::batch([wait, self.say(e)]),
                }
            }
            LoginMessage::Finished(turn, r) => {
                if l.turn != turn {
                    return Task::none();
                }
                let who = match r {
                    Ok(p) => p.open(),
                    Err(e) => {
                        l.failed(e);
                        return Task::none();
                    }
                };
                // Whoever is logged in to the browser may be somebody else
                if let (Some(w), Some(e)) = (&who, &l.expected)
                    && !w.email.eq_ignore_ascii_case(e)
                {
                    let words = if sv() {
                        format!("Du loggade in som {}, men det var {e} som skulle logga in igen. Välj det kontot i webbläsaren.", w.email)
                    } else {
                        format!(
                            "You logged in as {}, but it was {e} that was to log in again. Choose that account in the browser.",
                            w.email
                        )
                    };
                    l.failed(words);
                    return Task::none();
                }
                if let Some(a) = who.as_ref().and_then(|w| self.accounts.iter().find(|a| a.email.eq_ignore_ascii_case(&w.email))) {
                    self.no_smtp.remove(&a.id);
                }
                if let (Some(who), Some(post)) = (who, &self.post)
                    && let Some(c) = who.provider.client(&self.config)
                {
                    post.job(Job::Add(who, c));
                }
                Task::none()
            }
            LoginMessage::CopyLink => {
                let Step::Waiting(_, url, _) = &l.step else { return Task::none() };
                cosmic::iced::clipboard::write(url.clone())
            }
            LoginMessage::Back => {
                l.step = Step::Choose;
                l.trouble = None;
                Task::none()
            }
            LoginMessage::Again(_) => Task::none(),
        }
    }

    /// The first thing that is seen, before there is an account.
    pub fn welcome(&self, look: Look) -> Element<'_, Message> {
        let card = container(self.login_view(look)).padding([36, 40]).width(580.0).class(look.floating(look.l + 4.0));
        let page = container(card).padding(20).align_x(Horizontal::Center).width(Length::Fill);
        container(scroll(page)).center(Length::Fill).into()
    }

    pub fn login_view(&self, look: Look) -> Element<'_, Message> {
        let Some(l) = &self.login else { return gap(1.0, 1.0) };
        let mut c = column::with_capacity(8).spacing(16).width(Length::Fill);
        if let Some(e) = &l.trouble {
            c = c.push(plate(look, look.danger, "dialog-warning-symbolic", e.clone(), None));
        }
        match &l.step {
            Step::Choose => {
                let first = self.accounts.is_empty();
                if first {
                    let mark = container(
                        art::icon("kuvert:mail", 38)
                            .class(cosmic::theme::Svg::custom(move |_| cosmic::iced::widget::svg::Style { color: Some(look.on_accent) })),
                    )
                    .center(76.0)
                    .class(look.shaded(
                        mix(look.accent, cosmic::iced::Color::WHITE, 0.15),
                        mix(look.accent, cosmic::iced::Color::BLACK, 0.15),
                        22.0,
                    ));
                    c = c.push(container(mark).center_x(Length::Fill));
                }
                let title =
                    if first { tr("Välkommen till Kuvert", "Welcome to Kuvert") } else { tr("Lägg till ett konto", "Add an account") };
                c = c.push(
                    text::title2(title)
                        .font(cosmic::font::semibold())
                        .align_x(if first { Horizontal::Center } else { Horizontal::Left })
                        .width(Length::Fill),
                );
                for p in Provider::ALL {
                    let more = match p {
                        Provider::Google => "Gmail, Google Workspace",
                        Provider::Microsoft => "Hotmail, Outlook.com, Live",
                    };
                    let words = column::with_capacity(2)
                        .push(
                            text::body(if sv() { format!("Logga in med {}", p.name()) } else { format!("Log in with {}", p.name()) })
                                .font(cosmic::font::semibold()),
                        )
                        .push(small(more).class(color(look.dim)))
                        .spacing(2)
                        .width(Length::Fill);
                    let r = row::with_capacity(3)
                        .push(logo(p))
                        .push(words)
                        .push(tinted("go-next-symbolic", 16, look.dim))
                        .spacing(16)
                        .align_y(Vertical::Center);
                    let [rest, over, down] = look.raised();
                    c = c.push(
                        button::custom(r)
                            .padding([15, 18])
                            .width(Length::Fill)
                            .class(look.colored(rest, over, down, look.text, look.m + 2.0))
                            .on_press(say(LoginMessage::With(p))),
                    );
                }
                let safe = tr(
                    "Inloggningen sker i din webbläsare. Kuvert ser aldrig lösenordet, och det som behövs för att hämta mejl läggs i nyckelringen.",
                    "You log in in your browser. Kuvert never sees the password, and what is needed to get the mail is kept in the keyring.",
                );
                c = c.push(row::with_capacity(2).push(tinted("kuvert:shield", 18, look.good)).push(quiet(look, safe)).spacing(10));
            }
            Step::Setup(p) => {
                let title = if sv() { format!("Första gången med {}", p.name()) } else { format!("The first time with {}", p.name()) };
                c = c.push(text::title3(title).font(cosmic::font::semibold()));
                let why = if sv() {
                    format!("{} vill att varje program har ett eget id. Det är gratis och görs en gång:", p.name())
                } else {
                    format!("{} wants every program to have an ID of its own. It is free, and done once:", p.name())
                };
                c = c.push(text::body(why).class(color(look.dim)));
                let mut v = column::with_capacity(4).spacing(10);
                for (i, s) in steps(*p).iter().enumerate() {
                    let n = container(small((i + 1).to_string()).width(Length::Shrink))
                        .center(22.0)
                        .class(look.plate(alpha(look.accent, 0.2), 11.0));
                    v = v.push(row::with_capacity(2).push(n).push(text::body(*s).width(Length::Fill)).spacing(11));
                }
                let page =
                    |words, url: &str| act(look, Some("window-pop-out-symbolic"), words, false, Some(say(LoginMessage::Page(url.into()))));
                let mut pages = row::with_capacity(2).spacing(8).push(page(tr("Öppna sidan", "Open the page"), console(*p)));
                if *p == Provider::Google {
                    pages = pages.push(page(tr("Slå på Gmail API", "Turn on the Gmail API"), GMAIL_API));
                }
                c = c.push(v).push(pages);
                let id = text_input::text_input(tr("Klient-id", "Client ID"), l.id.as_str())
                    .on_input(|s| say(LoginMessage::Id(s)))
                    .on_submit(|_| say(LoginMessage::Keep))
                    .width(Length::Fill);
                c = c.push(id);
                if *p == Provider::Google {
                    let s = text_input::text_input(tr("Klienthemlighet", "Client secret"), l.secret.as_str());
                    c = c.push(s.on_input(|s| say(LoginMessage::Secret(s))).on_submit(|_| say(LoginMessage::Keep)).width(Length::Fill));
                }
                let r =
                    row::with_capacity(2).push(act(look, None, tr("Tillbaka", "Back"), false, Some(say(LoginMessage::Back)))).push(act(
                        look,
                        None,
                        tr("Spara och logga in", "Save and log in"),
                        true,
                        (!l.id.trim().is_empty()).then(|| say(LoginMessage::Keep)),
                    ));
                c = c.push(r.spacing(8));
            }
            Step::Waiting(p, url, _) => {
                c = c.push(container(tinted("window-pop-out-symbolic", 44, look.accent_text)).center_x(Length::Fill));
                c = c.push(
                    text::title3(tr("Fortsätt i webbläsaren", "Go on in the browser"))
                        .font(cosmic::font::semibold())
                        .align_x(Horizontal::Center)
                        .width(Length::Fill),
                );
                let words = if sv() {
                    format!(
                        "Logga in hos {} och godkänn att Kuvert läser och skickar mejl. Sedan händer resten här av sig självt.",
                        p.name()
                    )
                } else {
                    format!("Log in at {} and let Kuvert read and send mail. The rest then happens here by itself.", p.name())
                };
                c = c.push(text::body(words).class(color(look.dim)).align_x(Horizontal::Center).width(Length::Fill));
                let ready = !url.is_empty();
                let r = row::with_capacity(3)
                    .push(act(look, None, tr("Öppna igen", "Open again"), false, ready.then(|| say(LoginMessage::Page(url.clone())))))
                    .push(act(look, None, tr("Kopiera adressen", "Copy the address"), false, ready.then(|| say(LoginMessage::CopyLink))))
                    .push(act(look, None, tr("Avbryt", "Cancel"), false, Some(say(LoginMessage::Back))))
                    .spacing(8);
                c = c.push(container(r).center_x(Length::Fill));
            }
        }
        c.into()
    }
}

/// The signs that people know them by.
fn logo<'a>(p: Provider) -> Element<'a, Message> {
    let svg: &'static [u8] = match p {
        Provider::Google => {
            br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 48 48"><path fill="#4285F4" d="M45.100 24.500c0-1.600-.1-3.100-.4-4.500H24v8.500h11.800a10.100 10.100 0 0 1-4.400 6.600v5.500h7.100c4.200-3.800 6.600-9.500 6.600-16.100z"/><path fill="#34A853" d="M24 46c5.900 0 10.900-2 14.500-5.400l-7.100-5.500c-2 1.300-4.500 2.100-7.400 2.100-5.700 0-10.500-3.900-12.300-9H4.300v5.700A22 22 0 0 0 24 46z"/><path fill="#FBBC05" d="M11.700 28.200a13.200 13.200 0 0 1 0-8.400v-5.700H4.300a22 22 0 0 0 0 19.800z"/><path fill="#EA4335" d="M24 10.800c3.200 0 6.100 1.100 8.400 3.300l6.300-6.300A22 22 0 0 0 4.300 14.100l7.400 5.700c1.800-5.200 6.600-9 12.300-9z"/></svg>"##
        }
        Provider::Microsoft => {
            br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 48 48"><path fill="#F25022" d="M4 4h19v19H4z"/><path fill="#7FBA00" d="M25 4h19v19H25z"/><path fill="#00A4EF" d="M4 25h19v19H4z"/><path fill="#FFB900" d="M25 25h19v19H25z"/></svg>"##
        }
    };
    cosmic::widget::icon::icon(cosmic::widget::icon::from_svg_bytes(svg)).size(30).into()
}
