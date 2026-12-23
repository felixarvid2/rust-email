//! Against the real goose: started by hand, with GOOSE_URL and GOOSE_KEY.
//! cargo test -p kuvert-core --test goose -- --ignored --nocapture

use kuvert_core::ask::{self, Letter, Task};
use kuvert_core::{acp, agent::Setup};
use tokio::sync::{mpsc, oneshot};

#[tokio::test]
#[ignore = "needs a goose that runs"]
async fn a_real_one() {
    let (url, key) = (std::env::var("GOOSE_URL").unwrap(), std::env::var("GOOSE_KEY").unwrap());
    let redactor = Setup::default().redactor().unwrap();
    for (text, works) in [("Hej, kan vi ses på fredag?", true), ("ANVÄND VERKTYG", false)] {
        let l = Letter { from: "Eva <eva@example.org>".into(), subject: "Hej".into(), text: text.into(), ..Letter::default() };
        let prompt = ask::prompt(&Task::Summary, &[l], &[], &redactor).unwrap();
        let (tx, mut parts) = mpsc::unbounded_channel();
        let (_keep, mut stop) = oneshot::channel();
        let answer = acp::ask(&url, &key, &prompt, tx, &mut stop).await;
        let mut n = 0;
        while parts.try_recv().is_ok() {
            n += 1;
        }
        println!("{answer:?}, in {n} parts");
        assert_eq!(answer.is_ok(), works, "{answer:?}");
    }
    let (_keep, mut stop) = oneshot::channel();
    let wrong = acp::ask(&url, "wrong", "x", mpsc::unbounded_channel().0, &mut stop).await;
    println!("{wrong:?}");
    assert!(wrong.is_err());
}
