//! Reading a filed route.
//!
//! [`parse_route`] turns the text of a route into [`Token`]s, each known by its
//! shape alone: nothing says whether a fix or a procedure exists. Eight rules,
//! in this order, on the route in (ASCII) capitals:
//!
//! 1. The route is split at white space. The marks `+ * , ;` around a word go.
//! 2. A speed and level group after a slash goes and the word stays
//!    (`DVC/N0450F350` is `DVC`). So does a runway after a slash (`KDEN/16R`).
//! 3. Two or more dots separate words (`DVC..HBU`), and so do several single
//!    ones. A word with exactly one dot stays whole for rule 7.
//! 4. `DCT` and speed and level groups on their own (`N0491F410`) go.
//! 5. The first and the last word go when they are the departure or the arrival,
//!    as ICAO or FAA code (`KDEN`, `DEN`). Which word is first or last is
//!    settled before rule 4. The arrival's FAA code stays as the navaid of that
//!    name when the route leads to it: when it is all that is left, or after an
//!    airway or the SID (`CYS`, `V389 PUB`, `PIKES3 PUB`).
//! 6. The words `SID` and `STAR` go.
//! 7. `BAYLR6.TEHRU` is the SID BAYLR with the transition TEHRU, and
//!    `TEHRU.ANAAY3` the STAR ANAAY with that transition. Any other word with
//!    one dot is unknown.
//! 8. The rest by shape: a coordinate, a point (a fix, a navaid, a grid point
//!    like `KD54U`, a fix with radial and distance like `SAT105012`), an airway
//!    or a procedure. A procedure is a SID as the first word left, a STAR as the
//!    last. Anything else is unknown.
//!
//! Each name keeps its place in the route as filed, so that a page can mark it.

use super::rules::Name;
use std::ops::Range;

/// A route, read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParsedRoute {
    /// In the route's order.
    pub tokens: Vec<Token>,
    /// The tokens' names, in the same order. A procedure filed with a transition
    /// gives two; an unknown word gives none.
    pub names: Vec<RouteName>,
    /// What rules 1, 2 and 4 to 6 took out: first the marks and groups around
    /// words, then the words.
    pub dropped: Vec<String>,
    /// All words of the route in order, without the marks and runways around them.
    pub(super) parts: Vec<Part>,
}

/// A part of a route as filed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Part {
    /// A name with the speed and level group after it (`DVC/N0450F350`), `DCT`, a
    /// group on its own, or an unknown word.
    pub text: String,
    /// Which of the route's names it is.
    pub name: Option<usize>,
    /// An airport at the route's end, `SID` or `STAR`: no part of the way.
    pub is_extra: bool,
}

/// A word between two spaces or two dots.
struct Word<'a> {
    text: &'a str,
    /// The speed and level group filed after it.
    group: Option<&'a str>,
}

/// One word of a route.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Token {
    Sid(Procedure),
    Star(Procedure),
    /// A procedure in mid-route: a SID or a STAR, its place unclear.
    Procedure(Procedure),
    Airway(String),
    /// A fix, a navaid, a grid point, or a fix with radial and distance.
    Point(String),
    Coordinate(String),
    /// Of no known shape. It is no name, so no rule is broken by it.
    Unknown(String),
}

/// A filed SID or STAR.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Procedure {
    /// Without the revision: `BAYLR`.
    pub name: String,
    /// The revision: `6`, `3A`. Only for display.
    pub rev: String,
    /// The transition, if it was filed with a dot.
    pub transition: Option<String>,
}

/// A name of a route, as the rules see it and as it was filed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteName {
    pub name: Name,
    /// With the revision: `ROCKI7`.
    pub filed: String,
    /// Its bytes in the route as filed.
    pub place: Range<usize>,
}

impl ParsedRoute {
    /// The SID's name, without its revision.
    pub fn sid(&self) -> Option<&str> {
        self.tokens.iter().find_map(|token| match token {
            Token::Sid(procedure) => Some(procedure.name.as_str()),
            _ => None,
        })
    }

    /// The STAR's name, without its revision.
    pub fn star(&self) -> Option<&str> {
        self.tokens.iter().rev().find_map(|token| match token {
            Token::Star(procedure) => Some(procedure.name.as_str()),
            _ => None,
        })
    }

    /// Whether it leads straight from the departure to the arrival: there is nothing
    /// in it but `DCT`, speed and level groups and the two airports.
    pub fn is_direct(&self) -> bool {
        let is_word = |word: &String| word == "SID" || word == "STAR";
        self.tokens.is_empty() && !self.parts.is_empty() && !self.dropped.iter().any(is_word)
    }

    /// Whether its first name is a fix with radial and distance. A client writes
    /// the point where the flight is there when a route is changed in the air, so
    /// the start as filed is gone.
    pub fn starts_at_radial_and_distance(&self) -> bool {
        let first = self.names.first();
        first.is_some_and(|name| is_radial_and_distance(&name.filed))
    }

    /// The names the flight still has before it: all of them, or those after the
    /// radial and distance the route starts at.
    pub fn ahead(&self) -> &[RouteName] {
        &self.names[usize::from(self.starts_at_radial_and_distance())..]
    }
}

impl Token {
    /// The names of a word that starts at this byte.
    fn names(&self, start: usize) -> Vec<RouteName> {
        let plain = |text: &String| (Name::Exact(text.clone()), text.clone());
        let numbered = |procedure: &Procedure| {
            let filed = format!("{}{}", procedure.name, procedure.rev);
            (Name::Procedure(procedure.name.clone()), filed)
        };
        let parts = match self {
            Self::Sid(procedure) | Self::Procedure(procedure) => {
                let transition = procedure.transition.as_ref().map(plain);
                [Some(numbered(procedure)), transition]
            }
            Self::Star(procedure) => {
                let transition = procedure.transition.as_ref().map(plain);
                [transition, Some(numbered(procedure))]
            }
            Self::Airway(text) | Self::Point(text) | Self::Coordinate(text) => {
                [Some(plain(text)), None]
            }
            Self::Unknown(_) => [None, None],
        };
        let mut start = start;
        let names = parts.into_iter().flatten().map(|(name, filed)| {
            let place = start..start + filed.len();
            // after the dot
            start = place.end + 1;
            RouteName { name, filed, place }
        });
        names.collect()
    }
}

/// Where a STAR's own fix stands that is right before the STAR at the end of the
/// names: 1 for `IRK SHAIN SHAIN#`.
pub(super) fn own_fix<'a>(
    mut names: impl DoubleEndedIterator<Item = &'a Name> + ExactSizeIterator,
) -> Option<usize> {
    let (star, fix) = (names.next_back()?, names.next_back()?);
    match (fix, star) {
        (Name::Exact(fix), Name::Procedure(star)) if fix == star => Some(names.len()),
        _ => None,
    }
}

/// Read a route. The departure and the arrival, as filed, are only there to
/// take them out of the route's ends.
pub fn parse_route(route: &str, departure: &str, arrival: &str) -> ParsedRoute {
    // as long as the filed one, byte for byte
    let route = route.to_ascii_uppercase();
    let mut dropped = Vec::new();
    let mut words: Vec<Word> = Vec::new();
    for word in route.split_whitespace() {
        // rule 1
        let marks = |c: char| "+*,;".contains(c);
        let mut clean = word.trim_matches(marks);
        if clean.len() < word.len() {
            dropped.push(word.replacen(clean, "", 1));
        }
        // rule 2
        let mut group = None;
        if let Some((before, after)) = clean.split_once('/')
            && (is_speed_and_level(after) || is_runway(after))
        {
            dropped.push(format!("/{after}"));
            clean = before;
            group = is_speed_and_level(after).then_some(after);
        }
        let before = words.len();
        let mut add = |text| words.push(Word { text, group: None });
        // rule 3
        for part in split_at_dots(clean) {
            if part.matches('.').count() == 1 {
                add(part);
            } else {
                part.split('.')
                    .filter(|part| !part.is_empty())
                    .for_each(&mut add);
            }
        }
        if let Some(last) = words[before..].last_mut() {
            last.group = group;
        }
    }

    let ends = [departure, arrival].map(airport_codes).concat();
    let last = words.len().saturating_sub(1);
    let mut left: Vec<&str> = Vec::new();
    // the words, and whether each is left
    let mut all: Vec<(Word, bool)> = Vec::new();
    let is_arrivals_faa_code =
        |word: &str| word.len() == 3 && airport_codes(arrival).iter().any(|code| code == word);
    for (index, filed) in words.into_iter().enumerate() {
        let word = filed.text;
        let leads_to_navaid = match left.as_slice() {
            [] => true,
            [sid] if procedure(sid).is_some() => true,
            [.., before] => is_airway(before),
        };
        let is_navaid = index == last && leads_to_navaid && is_arrivals_faa_code(word);
        let is_end = (index == 0 || index == last) && !is_navaid;
        // rules 4, 5 and 6
        let is_left = !(word == "DCT"
            || is_speed_and_level(word)
            || (is_end && ends.iter().any(|code| code == word))
            || word == "SID"
            || word == "STAR");
        if is_left {
            left.push(word);
        } else {
            dropped.push(word.to_string());
        }
        all.push((filed, is_left));
    }

    let last = left.len().saturating_sub(1);
    let mut parsed = ParsedRoute {
        dropped,
        ..Default::default()
    };
    for (filed, is_left) in all {
        let word = filed.text;
        let from = parsed.names.len();
        if is_left {
            let index = parsed.tokens.len();
            let token = token(word, index == 0, index == last);
            // each word is a part of the route's text
            let start = word.as_ptr().addr() - route.as_ptr().addr();
            parsed.names.extend(token.names(start));
            parsed.tokens.push(token);
        }
        let names = parsed.names[from..].iter().enumerate();
        parsed.parts.extend(names.map(|(index, name)| Part {
            text: name.filed.clone(),
            name: Some(from + index),
            is_extra: false,
        }));
        if parsed.names.len() == from {
            parsed.parts.push(Part {
                text: word.to_string(),
                name: None,
                is_extra: !(is_left || word == "DCT" || is_speed_and_level(word)),
            });
        }
        if let (Some(group), Some(part)) = (filed.group, parsed.parts.last_mut()) {
            part.text = format!("{}/{group}", part.text);
        }
    }
    parsed
}

/// The word's parts between two or more dots in a row.
fn split_at_dots(word: &str) -> impl Iterator<Item = &str> {
    // after a split at every "..", a third dot is left at a part's start
    let mut parts = word.split("..").enumerate();
    std::iter::from_fn(move || {
        parts.next().map(|(index, part)| match index {
            0 => part,
            _ => part.strip_prefix('.').unwrap_or(part),
        })
    })
    .filter(|part| !part.is_empty())
}

/// An airport's codes in a route: as filed, and its other form of ICAO and FAA
/// code (`KDEN` and `DEN`).
fn airport_codes(filed: &str) -> Vec<String> {
    let code = filed.trim().to_uppercase();
    let is_letters = code.bytes().all(|b| b.is_ascii_uppercase());
    let other = match code.strip_prefix('K') {
        Some(faa) if code.len() == 4 => Some(faa.to_string()),
        _ if code.len() == 3 && is_letters => Some(format!("K{code}")),
        _ => None,
    };
    let codes = [Some(code), other].into_iter().flatten();
    codes.filter(|code| !code.is_empty()).collect()
}

/// Rules 7 and 8.
fn token(word: &str, is_first: bool, is_last: bool) -> Token {
    let text = word.to_string();
    if let Some((before, after)) = word.split_once('.') {
        let with = |procedure: Option<Procedure>, transition: &str| {
            let transition = is_point(transition).then(|| transition.to_string());
            Some(Procedure {
                transition: Some(transition?),
                ..procedure?
            })
        };
        if let Some(sid) = with(procedure(before), after) {
            return Token::Sid(sid);
        }
        if let Some(star) = with(procedure(after), before) {
            return Token::Star(star);
        }
        return Token::Unknown(text);
    }
    if is_coordinate(word) {
        Token::Coordinate(text)
    } else if is_grid_point(word) || is_radial_and_distance(word) {
        Token::Point(text)
    } else if is_airway(word) {
        Token::Airway(text)
    } else if let Some(procedure) = procedure(word) {
        match (is_first, is_last) {
            (true, _) => Token::Sid(procedure),
            (_, true) => Token::Star(procedure),
            _ => Token::Procedure(procedure),
        }
    } else if is_point(word) {
        Token::Point(text)
    } else {
        Token::Unknown(text)
    }
}

/// A run of capitals or of digits in a word, with its text.
#[derive(Debug, Clone, Copy)]
enum Run<'a> {
    Letters(usize, &'a str),
    Digits(usize),
}
use Run::{Digits, Letters};

/// The word's runs, or none if it has any other character. No shape here has
/// more than four.
fn runs(word: &str) -> Vec<Run<'_>> {
    let is_letter = |b: &u8| b.is_ascii_uppercase();
    if !word.bytes().all(|b| is_letter(&b) || b.is_ascii_digit()) {
        return Vec::new();
    }
    let mut runs = Vec::new();
    let mut rest = word;
    while let Some(first) = rest.as_bytes().first() {
        let in_run = |b: &u8| is_letter(b) == is_letter(first);
        let length = rest.bytes().take_while(in_run).count();
        let (run, after) = rest.split_at(length);
        runs.push(if is_letter(first) {
            Letters(length, run)
        } else {
            Digits(length)
        });
        rest = after;
    }
    runs
}

/// `N0450F350`, `M084F390`, `K0830S1130`.
fn is_speed_and_level(word: &str) -> bool {
    matches!(
        runs(word)[..],
        [
            Letters(1, "N" | "K" | "M"),
            Digits(3..=4),
            Letters(1, "F" | "A" | "S" | "M"),
            Digits(3..=4)
        ]
    )
}

/// `02`, `16R`, `RW16R`.
fn is_runway(word: &str) -> bool {
    matches!(
        runs(word.strip_prefix("RW").unwrap_or(word))[..],
        [Digits(2)] | [Digits(2), Letters(1, "L" | "R" | "C")]
    )
}

/// `45N105W`, `4530N10530W`, `453015N1053010W`, `5530N`, `55N30`.
fn is_coordinate(word: &str) -> bool {
    matches!(
        runs(word)[..],
        [
            Digits(2 | 4 | 6),
            Letters(1, "N" | "S"),
            Digits(2..=7),
            Letters(1, "E" | "W")
        ] | [Digits(4), Letters(1, "N" | "S" | "E" | "W")]
            | [Digits(2), Letters(1, "N" | "S" | "E" | "W"), Digits(2)]
    )
}

/// A point of the navigation reference system: `KD54U`.
fn is_grid_point(word: &str) -> bool {
    matches!(runs(word)[..], [Letters(2, _), Digits(2), Letters(1, _)])
}

/// `SAT105012`.
fn is_radial_and_distance(word: &str) -> bool {
    matches!(runs(word)[..], [Letters(2..=5, _), Digits(6)])
}

/// `J60`, `Q88`, `UL607`.
pub(super) fn is_airway(word: &str) -> bool {
    matches!(
        runs(word)[..],
        [Letters(1..=2, _), Digits(1..=4)] | [Letters(1..=2, _), Digits(1..=4), Letters(1, _)]
    )
}

fn is_point(word: &str) -> bool {
    matches!(runs(word)[..], [Letters(2..=5, _)])
}

/// `BAYLR6`, `LAZET3A`.
fn procedure(word: &str) -> Option<Procedure> {
    let ([Letters(3..=6, name), Digits(1)] | [Letters(3..=6, name), Digits(1), Letters(1, _)]) =
        runs(word)[..]
    else {
        return None;
    };
    Some(Procedure {
        name: name.to_string(),
        rev: word.strip_prefix(name)?.to_string(),
        transition: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use itertools::Itertools;

    /// Departure, arrival, route, its tokens, and what was dropped. The first 20
    /// are real routes from the VATSIM feed.
    type Row = (
        &'static str,
        &'static str,
        &'static str,
        &'static str,
        &'static str,
    );

    #[rustfmt::skip]
    const ROUTES: &[Row] = &[
        // 1
        ("KDEN", "KSLC", "ZIMMR4 CHNGY EKR RACER JAZZZ1", "sid ZIMMR# (rev. 4); point CHNGY; point EKR; point RACER; star JAZZZ# (rev. 1)", ""),
        // 2
        ("KDEN", "KLAS", "CONNR8 WERNR ZAKRY CHESZ GGAPP CHOWW4", "sid CONNR# (rev. 8); point WERNR; point ZAKRY; point CHESZ; point GGAPP; star CHOWW# (rev. 4)", ""),
        // 3
        ("KDEN", "KLAS", "CONNR8 WERNR DCT ZAKRY DCT CHESZ DCT GGAPP CHOWW4", "sid CONNR# (rev. 8); point WERNR; point ZAKRY; point CHESZ; point GGAPP; star CHOWW# (rev. 4)", "DCT DCT DCT"),
        // 4
        ("KDEN", "KAUS", "SLEEK2 SLEEK PNH J17 ABI DILLO LAIKS4", "sid SLEEK# (rev. 2); point SLEEK; point PNH; airway J17; point ABI; point DILLO; star LAIKS# (rev. 4)", ""),
        // 5
        ("KDEN", "KMKE", "CHUWY1 CHUWY Q92 KUTCH MZEEE OGECA GOPAC3", "sid CHUWY# (rev. 1); point CHUWY; airway Q92; point KUTCH; point MZEEE; point OGECA; star GOPAC# (rev. 3)", ""),
        // 6
        ("KDEN", "KCMH", "EMMYS8 ZIRKL BIE KK63I NORIS CUBAT JADUB DUBLN1", "sid EMMYS# (rev. 8); point ZIRKL; point BIE; point KK63I; point NORIS; point CUBAT; point JADUB; star DUBLN# (rev. 1)", ""),
        // 7
        ("KHOU", "KDEN", "STYCK8 DOLEY MRMAC ROLLS TOTOE HALEN NIIXX4", "sid STYCK# (rev. 8); point DOLEY; point MRMAC; point ROLLS; point TOTOE; point HALEN; star NIIXX# (rev. 4)", ""),
        // 8
        ("KONT", "KDEN", "SNSHN5 LAS J146 DICEE BUMMP SSKII4", "sid SNSHN# (rev. 5); point LAS; airway J146; point DICEE; point BUMMP; star SSKII# (rev. 4)", ""),
        // 9
        ("KFCI", "KASE", "DCT READE DCT LYH DCT FLASK DCT UNCKL DCT DAAVE DCT MCI J80 CATTS DCT CUGGA DCT DORPH MMARY1", "point READE; point LYH; point FLASK; point UNCKL; point DAAVE; point MCI; airway J80; point CATTS; point CUGGA; point DORPH; star MMARY# (rev. 1)", "DCT DCT DCT DCT DCT DCT DCT DCT"),
        // 10
        ("KDPA", "KEGE", "OBENE3 OGALE WIZZR VAAIL1", "sid OBENE# (rev. 3); point OGALE; point WIZZR; star VAAIL# (rev. 1)", ""),
        // 11
        ("KEGE", "KBJC", "BEVVR1 APRES BJC", "sid BEVVR# (rev. 1); point APRES", "BJC"),
        // 12
        ("KDFW", "KRAP", "BLECO8 ZEMMA END PENUT ELJAY RAP", "sid BLECO# (rev. 8); point ZEMMA; point END; point PENUT; point ELJAY", "RAP"),
        // 13
        ("KTEX", "KSEZ", "CEZ", "point CEZ", ""),
        // 14
        ("CYUL", "LPPT", "ANTEG DCT OBRON DCT MOBUB DCT EBMOS DCT IMORI DCT KITOP DCT CEFOU DCT ELSIR/M080F390 DCT 50N050W 50N040W 48N030W 45N020W DCT BANAL/N0443F390 DCT LAZET LAZET3A/02", "point ANTEG; point OBRON; point MOBUB; point EBMOS; point IMORI; point KITOP; point CEFOU; point ELSIR; coordinate 50N050W; coordinate 50N040W; coordinate 48N030W; coordinate 45N020W; point BANAL; point LAZET; star LAZET# (rev. 3A)", "/M080F390 /N0443F390 /02 DCT DCT DCT DCT DCT DCT DCT DCT DCT DCT"),
        // 15
        ("KLAX", "NTAA", "SUMMR2 FICKY DCT HILCO DCT 2825N12320W 1800N12935W/N0501F360 DCT BIGBY G575 WIBIG/N0495F380 G575 ORARE DCT ASOKI ASOKI4T", "sid SUMMR# (rev. 2); point FICKY; point HILCO; coordinate 2825N12320W; coordinate 1800N12935W; point BIGBY; airway G575; point WIBIG; airway G575; point ORARE; point ASOKI; star ASOKI# (rev. 4T)", "/N0501F360 /N0495F380 DCT DCT DCT DCT"),
        // 16
        ("KATL", "MROC", "SMLTZ3 WALET DCT ZPLEN Q79 VAULT/N0463F360 Q79 MCLAW Y442 FUNDI/N0467F350 UM335 ALVEK UM328 SELEK UZ403 PIRAS BARRA3P", "sid SMLTZ# (rev. 3); point WALET; point ZPLEN; airway Q79; point VAULT; airway Q79; point MCLAW; airway Y442; point FUNDI; airway UM335; point ALVEK; airway UM328; point SELEK; airway UZ403; point PIRAS; star BARRA# (rev. 3P)", "/N0463F360 /N0467F350 DCT"),
        // 17
        ("KOKC", "KDFW", "SAT105012 GUTZZ BOOVE7 KDFW", "point SAT105012; point GUTZZ; star BOOVE# (rev. 7)", "KDFW"),
        // 18
        ("KBDL", "KORD", "KBDL DCT KB72A DCT HUO51 DCT OCASA DCT KOLLR DCT JONLI DCT CRPSL DCT JUDYS DCT FDRCH ZANLA WATSN4 KORD", "point KB72A; unknown HUO51; point OCASA; point KOLLR; point JONLI; point CRPSL; point JUDYS; point FDRCH; point ZANLA; star WATSN# (rev. 4)", "KBDL DCT DCT DCT DCT DCT DCT DCT DCT KORD"),
        // 19
        ("KSFO", "KEWR", "TRUKN2 MOGEE Q122 LCU KU72Q BORGG/N0477F370 KD72W JUNUM KD72A OVR DSM EVOTE NELLS KEEHO J584 SLT FQM3", "sid TRUKN# (rev. 2); point MOGEE; airway Q122; point LCU; point KU72Q; point BORGG; point KD72W; point JUNUM; point KD72A; point OVR; point DSM; point EVOTE; point NELLS; point KEEHO; airway J584; point SLT; star FQM# (rev. 3)", "/N0477F370"),
        // 20
        ("ZZZZ", "ZZZZ", "", "", ""),
        // procedures with their transition, filed with a dot
        ("KDEN", "KSAN", "BAYLR6.TEHRU Q88 HAKMN TEHRU.ANAAY3", "sid BAYLR# (rev. 6), transition TEHRU; airway Q88; point HAKMN; star ANAAY# (rev. 3), transition TEHRU", ""),
        ("KDEN", "KSAN", "KDEN.BAYLR6.TEHRU..HBU.J10.FMN...DVC", "sid BAYLR# (rev. 6); point TEHRU; point HBU; airway J10; point FMN; point DVC", "KDEN"),
        ("KDEN", "KSAN", "DVC..HBU", "point DVC; point HBU", ""),
        ("KDEN", "KSAN", "DVC.HBU BAYLR6.ANAAY3 .DVC A1.DVC", "unknown DVC.HBU; unknown BAYLR6.ANAAY3; unknown .DVC; unknown A1.DVC", ""),
        // marks around words
        ("KDEN", "KSLC", "+ZIMMR4 CHNGY+ *EKR*, + RACER;", "sid ZIMMR# (rev. 4); point CHNGY; point EKR; point RACER", "+ + **, + ;"),
        // the airports, with a runway and in either form
        ("KDEN", "KASE", "KDEN/16R CONNR8 DBL KASE/RW15", "sid CONNR# (rev. 8); point DBL", "/16R /RW15 KDEN KASE"),
        ("DEN", "ASE", "KDEN DBL ASE", "point DBL", "KDEN ASE"),
        ("KAPA", "KDEN", "DEN KAPA LARKS4 KDEN/16R", "point KAPA; star LARKS# (rev. 4)", "/16R DEN KDEN"),
        // the arrival's FAA code is a navaid where the route leads to it
        ("KDEN", "KCYS", "CYS", "point CYS", ""),
        ("KDEN", "KCYS", "KCYS", "", "KCYS"),
        ("KDEN", "KPUB", "LUFSE V389 PUB", "point LUFSE; airway V389; point PUB", ""),
        ("KDEN", "KPUB", "PIKES3 DCT PUB KPUB", "sid PIKES# (rev. 3); point PUB", "DCT KPUB"),
        ("KDEN", "KPUB", "PIKES3 DCT PUB", "sid PIKES# (rev. 3); point PUB", "DCT"),
        ("KDEN", "KPUB", "KDEN PUB/N0250A110", "point PUB", "/N0250A110 KDEN"),
        ("KDEN", "KASE", "CONNR8 CONNR MMARY MMARY1 ASE", "sid CONNR# (rev. 8); point CONNR; point MMARY; star MMARY# (rev. 1)", "ASE"),
        ("KPUB", "KDEN", "PUB V389 LUFSE", "airway V389; point LUFSE", "PUB"),
        // speeds and levels
        ("KDEN", "KLAS", "N0491F410 DCT DVC/N0450F350 J60/M084F390 K0830S1130 HEC", "point DVC; airway J60; point HEC", "/N0450F350 /M084F390 N0491F410 DCT K0830S1130"),
        // the first word is settled before the groups go, so this KDEN stays
        ("KDEN", "KLAS", "N0491F410 KDEN DVC", "point KDEN; point DVC", "N0491F410"),
        // coordinates
        ("EGLL", "KDEN", "55N30 5530N 45N105W 4530N10530W 453015N1053010W 55X30 553N", "coordinate 55N30; coordinate 5530N; coordinate 45N105W; coordinate 4530N10530W; coordinate 453015N1053010W; unknown 55X30; unknown 553N", ""),
        // a procedure in mid-route, and the words SID and STAR
        ("KDEN", "KLAS", "SID CONNR8 DBL CHOWW4 LAS STAR", "sid CONNR# (rev. 8); point DBL; procedure CHOWW# (rev. 4); point LAS", "SID STAR"),
        // no known shape
        ("KDEN", "KLAS", "VIA A TOOLONG 12345 DVC/16X É J60É", "point VIA; unknown A; unknown TOOLONG; unknown 12345; unknown DVC/16X; unknown É; unknown J60É", ""),
        // small letters
        ("kden", "klas", "connr8 dct kd54u sat105012 ul607 klas", "sid CONNR# (rev. 8); point KD54U; point SAT105012; airway UL607", "DCT KLAS"),
        // one word is the first, not the last
        ("KSLC", "KDEN", "LONGZ4", "sid LONGZ# (rev. 4)", ""),
    ];

    /// As the table above writes it.
    fn shown(token: &Token) -> String {
        let named = |kind: &str, procedure: &Procedure| {
            let transition = procedure.transition.iter();
            format!(
                "{kind} {}# (rev. {}){}",
                procedure.name,
                procedure.rev,
                transition.map(|t| format!(", transition {t}")).join("")
            )
        };
        match token {
            Token::Sid(procedure) => named("sid", procedure),
            Token::Star(procedure) => named("star", procedure),
            Token::Procedure(procedure) => named("procedure", procedure),
            Token::Airway(text) => format!("airway {text}"),
            Token::Point(text) => format!("point {text}"),
            Token::Coordinate(text) => format!("coordinate {text}"),
            Token::Unknown(text) => format!("unknown {text}"),
        }
    }

    #[test]
    fn real_and_written_routes_give_their_tokens_and_dropped_words() {
        for (departure, arrival, route, tokens, dropped) in ROUTES {
            let parsed = parse_route(route, departure, arrival);
            assert_eq!(
                parsed.tokens.iter().map(shown).join("; "),
                *tokens,
                "{route}"
            );
            assert_eq!(parsed.dropped.join(" "), *dropped, "{route}");
        }
    }

    #[test]
    fn a_transition_is_a_name_of_its_own_in_the_routes_order() {
        let route = "BAYLR6.TEHRU J60 45N105W HUO51 DVC.HBU LARKS4 TEHRU.ANAAY3";
        let parsed = parse_route(route, "KDEN", "KSAN");
        let names = &parsed.names;
        let shown = names.iter().map(|name| name.name.to_string()).join(" ");
        // unknown words are no names
        assert_eq!(shown, "BAYLR# TEHRU J60 45N105W LARKS# TEHRU ANAAY#");
        let filed = names.iter().map(|name| name.filed.as_str()).join(" ");
        assert_eq!(filed, "BAYLR6 TEHRU J60 45N105W LARKS4 TEHRU ANAAY3");
        assert_eq!(
            (parsed.sid(), parsed.star()),
            (Some("BAYLR"), Some("ANAAY"))
        );
        assert_eq!(parse_route("DVC J60", "", "").sid(), None);
    }

    #[test]
    fn each_name_keeps_its_place_in_the_route_as_filed() {
        let places = |route: &str| {
            let parsed = parse_route(route, "KDEN", "KSAN");
            for name in &parsed.names {
                // capitals or not, it is the same text
                assert!(route[name.place.clone()].eq_ignore_ascii_case(&name.filed));
            }
            let places = parsed.names.iter();
            let places = places.map(|name| (name.place.start, name.place.end));
            places.collect::<Vec<_>>()
        };
        assert_eq!(places("DCT DVC DCT GUP"), [(4, 7), (12, 15)]);
        assert_eq!(places("kden/16r  +dvc/N0450F350,"), [(11, 14)]);
        // each name of a word with dots has its own part
        assert_eq!(
            places("BAYLR6.TEHRU tehru.anaay3"),
            [(0, 6), (7, 12), (13, 18), (19, 25)]
        );
        assert_eq!(
            places("KDEN.BAYLR6.TEHRU...HBU"),
            [(5, 11), (12, 17), (20, 23)]
        );
        // letters whose capital is longer or shorter, and a wide space
        assert_eq!(places("ŉßé\u{3000}ı DVC"), [(12, 15)]);
        assert_eq!(places("ŉ DVC ﬁx HBU"), [(3, 6), (12, 15)]);
    }
}
