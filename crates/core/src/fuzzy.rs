//! Fuzzy matching for the palette: the letters in order, not necessarily
//! next to each other. Higher is better.

pub fn score(query: &str, text: &str) -> Option<i32> {
    let q: Vec<char> = query.to_lowercase().chars().filter(|c| !c.is_whitespace()).collect();
    if q.is_empty() {
        return Some(0);
    }
    let original: Vec<char> = text.chars().collect();
    let t: Vec<char> = original.iter().map(|c| c.to_lowercase().next().unwrap_or(*c)).collect();
    // Every place the first letter is may start the best match
    t.iter().enumerate().filter(|(_, c)| **c == q[0]).filter_map(|(i, _)| from(&q, &t, &original, i)).max()
}

fn from(q: &[char], t: &[char], original: &[char], start: usize) -> Option<i32> {
    let (mut points, mut last, mut at) = (0, None::<usize>, start);
    for c in q {
        let i = at + t[at..].iter().position(|x| x == c)?;
        let boundary = i == 0 || !t[i - 1].is_alphanumeric() || (original[i].is_uppercase() && original[i - 1].is_lowercase());
        points += 10;
        if boundary {
            points += 15;
        }
        match last {
            Some(l) if l + 1 == i => points += 20,
            Some(l) => points -= (i - l).min(10) as i32,
            None => {}
        }
        last = Some(i);
        at = i + 1;
    }
    // Short names, and matches late in a path, first
    Some(points - (t.len() as i32) / 8)
}

/// Where some words are in a text, whatever the case of the letters is.
pub fn places(text: &str, words: &str) -> Vec<std::ops::Range<usize>> {
    let want: Vec<char> = words.chars().flat_map(char::to_lowercase).collect();
    if want.is_empty() {
        return vec![];
    }
    // One letter can be two when it is made small
    let all: Vec<(char, usize, usize)> =
        text.char_indices().flat_map(|(i, c)| c.to_lowercase().map(move |l| (l, i, i + c.len_utf8()))).collect();
    let (mut v, mut i) = (vec![], 0);
    while i + want.len() <= all.len() {
        if all[i..].iter().zip(&want).all(|(a, w)| a.0 == *w) {
            v.push(all[i].1..all[i + want.len() - 1].2);
            i += want.len();
        } else {
            i += 1;
        }
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn where_words_are() {
        assert_eq!(places("Åre är åre", "ÅRE"), [0..4, 9..13]);
        assert_eq!(places("aaaa", "aa"), [0..2, 2..4]);
        assert!(places("abc", "").is_empty() && places("ab", "abc").is_empty());
        assert_eq!(places("xİy", "i").first(), Some(&(1..3)));
    }

    #[test]
    fn ranks_sensibly() {
        assert_eq!(score("xyz", "Hämtningar"), None);
        assert!(score("häm", "Hämtningar").unwrap() > score("häm", "Hej allihopa mamma").unwrap_or(-99));
        assert!(score("dok", "/home/f/Dokument").unwrap() > score("dok", "/home/f/dator/ok").unwrap());
        assert!(score("lfs", "/home/felix/LFS").unwrap() > score("lfs", "/home/felix/shelfs").unwrap());
        assert_eq!(score("", "a"), Some(0));
    }
}
