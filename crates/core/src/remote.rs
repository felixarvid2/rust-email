//! What a letter may have fetched from the network, and only when the user
//! asks: its pictures, and to be taken off a list. A letter must not get
//! Kuvert to knock on the router, tell more than it has to, or wait for ever.

use image::ImageDecoder as _;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt as _;
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use url::{Host, Url};

use crate::{links, tr};

const MAX_PICTURE: usize = 12_000_000;
/// Of pictures as they lie in the memory, for one letter.
pub const MAX_ALL: usize = 200_000_000;
const MAX_SIDE: u32 = 1600;
const MAX_REDIRECTS: usize = 5;

/// Finds addresses, but only those out on the internet.
struct Public;

impl Resolve for Public {
    fn resolve(&self, name: Name) -> Resolving {
        Box::pin(async move {
            let found = tokio::net::lookup_host((name.as_str(), 0)).await?;
            let good: Vec<SocketAddr> = found.filter(|a| links::is_public(a.ip())).collect();
            if good.is_empty() {
                return Err("not a public address".into());
            }
            Ok(Box::new(good.into_iter()) as Addrs)
        })
    }
}

/// Encrypted, on the usual port, and at a name rather than a number.
fn fit(u: &Url) -> bool {
    u.scheme() == "https"
        && u.port().is_none()
        && u.username().is_empty()
        && match u.host() {
            Some(Host::Domain(d)) => {
                let d = d.trim_end_matches('.').to_lowercase();
                d.contains('.')
                    && !["local", "localhost", "internal", "lan", "home", "arpa", "localdomain"]
                        .contains(&d.rsplit('.').next().unwrap_or_default())
            }
            _ => false,
        }
}

fn client() -> Result<reqwest::Client, String> {
    let follow =
        reqwest::redirect::Policy::custom(|a| if a.previous().len() <= MAX_REDIRECTS && fit(a.url()) { a.follow() } else { a.stop() });
    reqwest::Client::builder()
        .https_only(true)
        .dns_resolver(Arc::new(Public))
        .redirect(follow)
        .referer(false)
        // One would look up the names itself, and `Public` would not be asked
        .no_proxy()
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(25))
        // The same for everybody: neither the program nor its version
        .user_agent("Mozilla/5.0")
        .build()
        .map_err(|e| e.to_string())
}

/// A picture that is ready to be shown.
#[derive(Clone, PartialEq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl std::fmt::Debug for Picture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Picture({}x{})", self.width, self.height)
    }
}

/// Read by safe code, with a limit: a small file can be a picture that would
/// fill the memory.
pub fn decode(data: &[u8]) -> Option<Picture> {
    let mut i = whole(data)?;
    if i.width() > MAX_SIDE || i.height() > MAX_SIDE * 3 {
        i = i.resize(MAX_SIDE, MAX_SIDE * 3, image::imageops::FilterType::Triangle);
    }
    let i = i.into_rgba8();
    (i.width() > 3 || i.height() > 3).then(|| Picture { width: i.width(), height: i.height(), rgba: i.into_raw() })
}

/// A picture as an address that holds all of it.
pub fn as_address(data: &[u8]) -> Option<String> {
    use base64::Engine as _;
    use image::ImageFormat as F;
    let kind = image::guess_format(data).ok().filter(|f| matches!(f, F::Png | F::Jpeg | F::Gif | F::WebP))?;
    Some(format!("data:{};base64,{}", kind.to_mime_type(), base64::engine::general_purpose::STANDARD.encode(data)))
}

impl Picture {
    pub fn png(&self) -> Option<Vec<u8>> {
        let mut out = std::io::Cursor::new(vec![]);
        image::write_buffer_with_format(&mut out, &self.rgba, self.width, self.height, image::ColorType::Rgba8, image::ImageFormat::Png)
            .ok()?;
        Some(out.into_inner())
    }
}

/// The middle of a picture, as a small square.
pub fn thumb(data: &[u8], side: u32) -> Option<Picture> {
    let i = whole(data)?;
    let least = i.width().min(i.height());
    let i = i.crop_imm((i.width() - least) / 2, (i.height() - least) / 2, least, least);
    let i = i.thumbnail_exact(side, side).into_rgba8();
    Some(Picture { width: side, height: side, rgba: i.into_raw() })
}

const MOST_IN_MEMORY: u64 = 200_000_000;

fn whole(data: &[u8]) -> Option<image::DynamicImage> {
    let mut r = image::ImageReader::new(std::io::Cursor::new(data)).with_guessed_format().ok()?;
    let mut l = image::Limits::default();
    l.max_image_width = Some(12_000);
    l.max_image_height = Some(12_000);
    l.max_alloc = Some(MOST_IN_MEMORY);
    r.limits(l);
    let mut decoder = r.into_decoder().ok()?;
    // The limit is only for what the decoder itself needs
    if decoder.total_bytes() > MOST_IN_MEMORY {
        return None;
    }
    // Phones write beside the picture how they were held
    let turned = decoder.orientation().ok();
    let mut i = image::DynamicImage::from_decoder(decoder).ok()?;
    if let Some(o) = turned {
        i.apply_orientation(o);
    }
    Some(i)
}

/// All the pictures in a letter that can be had, by their addresses.
pub async fn pictures(urls: Vec<String>) -> Result<Vec<(String, Picture)>, String> {
    let http = client()?;
    let mut left = MAX_ALL;
    let mut got = vec![];
    let mut all = futures::stream::iter(urls.into_iter().take(200))
        .map(|u| {
            let http = http.clone();
            async move {
                let data = picture(&http, &u).await?;
                let p = tokio::task::spawn_blocking(move || decode(&data)).await.ok()??;
                Some((u, p))
            }
        })
        .buffered(6);
    while let Some(p) = all.next().await {
        if let Some((u, p)) = p {
            let Some(l) = left.checked_sub(p.rgba.len()) else { break };
            left = l;
            got.push((u, p));
        }
    }
    Ok(got)
}

async fn picture(http: &reqwest::Client, u: &str) -> Option<Vec<u8>> {
    let mut url = Url::parse(u).ok()?;
    if url.scheme() == "http" {
        url.set_scheme("https").ok()?;
    }
    if !fit(&url) {
        return None;
    }
    let r = http.get(url).header("Accept", "image/webp,image/png,image/jpeg,image/gif").send().await.ok()?;
    if !r.status().is_success() {
        return None;
    }
    let mut body = r.bytes_stream();
    let mut data = vec![];
    while let Some(part) = body.next().await {
        data.extend_from_slice(&part.ok()?);
        if data.len() > MAX_PICTURE {
            return None;
        }
    }
    Some(data)
}

/// Asks the sender's server to be taken off the list (RFC 8058).
pub async fn unsubscribe(url: &str) -> Result<(), String> {
    let no = || tr("Avsändaren tog inte emot avregistreringen.", "The sender did not accept the request.").to_string();
    let u = Url::parse(url).ok().filter(fit).ok_or_else(no)?;
    let r = client()?.post(u).form(&[("List-Unsubscribe", "One-Click")]).send().await.map_err(|_| no())?;
    if r.status().is_success() { Ok(()) } else { Err(no()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_taken_on_its_side() {
        let mut jpeg = std::io::Cursor::new(vec![]);
        image::RgbImage::new(40, 20).write_to(&mut jpeg, image::ImageFormat::Jpeg).unwrap();
        let mut jpeg = jpeg.into_inner();
        let exif = b"Exif\0\0II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0";
        let mut part = vec![0xff, 0xe1, 0, exif.len() as u8 + 2];
        part.extend(exif);
        jpeg.splice(2..2, part);
        let p = decode(&jpeg).unwrap();
        assert_eq!((p.width, p.height), (20, 40));
        assert_eq!(thumb(&jpeg, 8).unwrap().rgba.len(), 8 * 8 * 4);
    }

    #[test]
    fn a_small_file_that_would_fill_the_memory() {
        // 7000 × 7000 with 16 bits for each colour: 392 MB, of nothing
        let mut png = std::io::Cursor::new(vec![]);
        let black = image::ImageBuffer::<image::Rgba<u16>, _>::new(7000, 7000);
        black.write_to(&mut png, image::ImageFormat::Png).unwrap();
        assert!(png.get_ref().len() < 3_000_000 && whole(png.get_ref()).is_none());
    }

    #[test]
    fn where_letters_may_not_reach() {
        let f = |s: &str| fit(&Url::parse(s).unwrap());
        assert!(f("https://a.example.com/x.png"));
        for bad in [
            "http://a.com/",
            "https://127.0.0.1/",
            "https://2130706433/",
            "https://[::1]/",
            "https://localhost/",
            "https://router.lan/",
            "https://a.com:8443/",
            "https://u@a.com/",
            "https://nas/",
            "https://x.localhost./",
            "ftp://a.com/",
        ] {
            assert!(!f(bad), "{bad}");
        }
    }

    #[tokio::test]
    async fn names_that_lead_home_are_not_found() {
        // Whatever the name, what it leads to decides
        let r = Public.resolve("localhost".parse().unwrap()).await;
        assert!(r.is_err());
        assert!(pictures(vec!["https://localhost/x".into(), "x".into()]).await.unwrap().is_empty());
        assert!(unsubscribe("https://127.0.0.1/").await.is_err());
    }

    #[test]
    fn pictures_with_limits() {
        let mut png = vec![];
        image::DynamicImage::new_rgb8(2000, 10).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let p = decode(&png).unwrap();
        assert_eq!(p.width, MAX_SIDE);
        assert!(as_address(&p.png().unwrap()).unwrap().starts_with("data:image/png;base64,iVBOR"));
        assert!(as_address(b"<svg onload=x>").is_none());
        let mut dot = vec![];
        image::DynamicImage::new_rgb8(1, 1).write_to(&mut std::io::Cursor::new(&mut dot), image::ImageFormat::Png).unwrap();
        assert!(decode(&dot).is_none() && decode(b"GIF89a").is_none() && decode(b"").is_none());
        // Says that it is 60000 by 60000
        png[16..24].copy_from_slice(&[0, 0, 0xEA, 0x60, 0, 0, 0xEA, 0x60]);
        assert!(decode(&png).is_none());
    }
}
