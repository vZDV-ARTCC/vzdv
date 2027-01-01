//! One route to offer a flight that breaks a rule.
//!
//! [`Checker::suggest`] looks at these in turn. The first that is Checked for the
//! same plan is the suggestion; a route that isn't is never offered.
//!
//! 1. A whole route of a rule that judges the flight, broken or not, a
//!    preference's first: its `suggest`, or the only sequence of a rule on the
//!    whole route.
//! 2. The filed route, mended: its start where a rule on the start is broken,
//!    then its end where one on the end or on a sequence `anywhere` is.
//!
//! A flight whose route was changed in the air has flown its start, so it gets
//! neither a whole route nor a new start.
//!
//! # The start
//!
//! The SID is one that all judging rules on the start accept. The filed SID goes,
//! and the first name left singles out the new one: it is a gate of it in
//! `ids.json`, or a point of it in `procedures.json` (never `DEN`), and of no
//! other accepted SID. If it is of none, a gate of another airport's SID will do,
//! when the accepted SID passes the fix that one is named after: ECHOO, for KAPA,
//! passes EEONS, and AKO is a gate of KDEN's EEONS. A name that doesn't single one
//! out, and is a point of the SID that went, goes too. What the new SID passes
//! before its last point goes as well. Then, with `P` the first fixes left:
//!
//! - `SID P2 ..` when `P1 P2` are on one of its transitions, which ends at `P2`;
//! - `SID P1 ..` when its path ends at `P1`;
//! - `SID T ..` when `P1` is on one transition of it only, which ends at `T`: what
//!   is filed up to `T` goes, or `P1` alone when `T` isn't filed;
//! - `SID F P1 ..` when every transition of the airport's SIDs that has `P1` comes
//!   there over the same `F`, a point where the new SID or a transition of it ends;
//! - `SID E P1 ..` else, with the point `E` where its path ends.
//!
//! So a new SID is always followed by the point where it ends or by one of its
//! transitions. Where neither follows (`ROCKI` has no path), or an airway would
//! lose its start, there is no route, but the transitions to choose from.
//!
//! A SID of radar vectors only (`CANYN`) leads over no point. Where it is the one
//! accepted SID, it takes the place of the filed one, and the route stays as filed.
//!
//! Where no name singles out a SID, the broken rule's `fallback` is the new start:
//! before what is left, from its last name on if that is filed too. No airway may
//! lose its start.
//!
//! # A departure gate
//!
//! A rule on a sequence `anywhere` that names no arrival is about the way out of an
//! area, and the fixes that meet it alone are the area's gates. The new route goes
//! over the gate that makes it the shortest. What is filed up to the first fix that
//! is farther from the departure airport than the gate goes, but for a SID of radar
//! vectors. Without navigation data, or when no point behind the gate has a known
//! place, there is no route.
//!
//! # The end
//!
//! The sequence is the one with the filed STAR, or the rule's only one, or else its
//! `fallback`. The route is cut where the sequence's first name is, or before the
//! STAR and the marked names right before that, and the sequence is added. The SID
//! stays, with the point where it or its transition ends. No airway may be left
//! without an end.
//!
//! A `fallback` goes where it leads on to the arrival: what is filed from the first
//! fix that is nearer to the arrival than the sequence's own first one goes, with the
//! airway to it. A fix far from ZDV, whose place isn't known, counts as nearer, but
//! not when the next one with a place isn't. Where the sequence ends with a fix, not
//! with a STAR, the filed route goes on behind it, with the first fix that is nearer
//! still, or with the STAR. Of several, the one that makes the shortest route is
//! taken. Without navigation data there is no route.
//!
//! # What it can't see
//!
//! But for a departure gate and a `fallback`, nothing here knows where a fix is. Each
//! name of a suggestion is a filed one or one of the files', and the rules are met,
//! but a detour in it goes unseen: a controller reads it before it is given to anyone.

use super::{
    check::{Checker, Flight, Judge, either, expected, filed_name},
    conflict::is_met_by,
    excerpt::{LEFT_OUT, excerpt},
    navdata::Position,
    parse,
    procedures::Departure,
    rules::{At, DIRECT, Level, Name, Requirement, names_arrival},
};
use itertools::Itertools;
use serde::Serialize;
use std::{collections::BTreeSet, ops::Range};

/// A route that is Checked, in place of the filed one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Suggestion {
    /// What to show of it, at least one part: a short route whole, of a long one
    /// what differs from the filed route and the names around it, with [`LEFT_OUT`]
    /// in place of the rest, which is as filed.
    pub parts: Vec<SuggestedPart>,
    /// All of it, with one space between its parts.
    pub route: String,
    /// Whether every SID and STAR of it has its current number. One without is
    /// written `CONNR#`, so the route can't be filed as it is.
    pub revision_known: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SuggestedPart {
    pub text: String,
    /// It is not in the filed route.
    pub changed: bool,
}

/// A part of a route in the making.
#[derive(Debug, Clone)]
struct Part {
    text: String,
    name: Option<Name>,
    /// Of a filed name, its bytes in the filed route.
    place: Option<Range<usize>>,
}

impl Part {
    fn is_direct(&self) -> bool {
        self.text == DIRECT
    }

    /// A SID or STAR that `procedures.json` doesn't have.
    fn has_no_revision(&self) -> bool {
        self.place.is_none() && self.text.ends_with('#')
    }
}

impl Checker {
    /// The route to offer, or what the rule accepts at which the mending stopped.
    pub(super) fn suggest(&self, flight: &Flight, judges: &[Judge]) -> Result<Suggestion, String> {
        let in_flight = flight.route.starts_at_radial_and_distance();
        let is_offered = |parts: &[Part]| {
            let texts = parts.iter().map(|part| match part.has_no_revision() {
                true => filed_name(&part.text),
                false => part.text.clone(),
            });
            !parts.is_empty() && self.is_checked(flight.plan, { texts }.join(" "))
        };

        let by_preference = judges
            .iter()
            .sorted_by_key(|judge| judge.rule.level != Level::Preferred);
        let whole = by_preference
            .filter(|_| !in_flight)
            .filter_map(whole_route)
            .map(|names| self.parts(names))
            .find(|parts| is_offered(parts));
        let found = match whole {
            Some(parts) => parts,
            None => {
                let parts = self.mended(flight, judges)?;
                let first = judges.iter().filter(|judge| !judge.is_met);
                let first = first.min_by_key(|judge| place(judge));
                let accepted =
                    || first.map_or_else(String::new, |judge| self.accepted(judge.requirement));
                is_offered(&parts).then_some(parts).ok_or_else(accepted)?
            }
        };
        Ok(suggestion(&flight.route.parts, found))
    }

    /// The filed route with its broken start and end put right, or what is
    /// accepted where that stopped.
    fn mended(&self, flight: &Flight, judges: &[Judge]) -> Result<Vec<Part>, String> {
        let broken = |places: &'static [At]| {
            judges.iter().filter(move |judge| {
                let at = at(judge.requirement);
                !judge.is_met && at.is_some_and(|at| places.contains(&at))
            })
        };
        let mut parts = filed_parts(flight);
        // the narrowest of the broken rules says most
        let start = broken(&[At::Start]).min_by_key(|judge| count(judge.requirement));
        if let Some(judge) = start {
            parts = if let Some(sid) = self.vectors_sid(judges) {
                self.take_sid(&mut parts);
                let first = parts.iter().position(|part| part.name.is_some());
                parts.drain(..first.unwrap_or(parts.len()));
                parts.insert(0, self.part(&Name::Procedure(sid.to_string())));
                parts
            } else {
                match self.new_sid(flight, judges, &mut parts) {
                    Some(sid) => self.with_transition(sid, parts, &flight.departure)?,
                    None => { self.fallback_start(flight, judge, parts) }
                        .ok_or_else(|| self.accepted(judge.requirement))?,
                }
            };
        }
        for judge in broken(&[At::End, At::Anywhere]) {
            let names: Vec<Name> = { parts.iter() }.filter_map(|p| p.name.clone()).collect();
            if !is_met_by(judge.requirement, &names) {
                let new = match is_about_the_way_out(judge) {
                    true => self.over_a_gate(flight, judge, parts),
                    false => self.new_end(flight, judge, parts),
                };
                parts = new.ok_or_else(|| self.accepted(judge.requirement))?;
            }
        }
        // nothing else can be mended
        let other = judges
            .iter()
            .find(|judge| !judge.is_met && matches!(at(judge.requirement), None | Some(At::Whole)));
        match other {
            Some(judge) => Err(self.accepted(judge.requirement)),
            None => Ok(parts),
        }
    }

    /// The one accepted SID, if it is one of radar vectors.
    fn vectors_sid<'a>(&self, judges: &[Judge<'a>]) -> Option<&'a str> {
        let sid = accepted_sids(judges).into_iter().exactly_one().ok()?;
        self.departure(sid)
            .filter(|sid| sid.is_vectors())
            .map(|_| sid)
    }

    /// Take the filed SID out. A lone procedure may be the STAR, and stays unless it
    /// is a known SID.
    fn take_sid(&self, parts: &mut Vec<Part>) -> Option<String> {
        let mut names = { parts.iter() }.filter_map(|part| part.name.as_ref());
        let Some(Name::Procedure(sid)) = names.next() else {
            return None;
        };
        if names.next().is_none() && self.departure(sid).is_none() {
            return None;
        }
        let sid = sid.clone();
        let index = parts.iter().position(|part| part.name.is_some())?;
        parts.drain(..=index);
        Some(sid)
    }

    /// The route over the departure gate that makes it the shortest.
    fn over_a_gate(
        &self,
        flight: &Flight,
        judge: &Judge,
        mut parts: Vec<Part>,
    ) -> Option<Vec<Part>> {
        let Requirement::Route { one_of, .. } = judge.requirement else {
            return None;
        };
        let navdata = self.navdata.as_ref()?;
        let from = navdata.airport(&flight.departure)?;
        let to = navdata.airport(&flight.arrival);
        let is_vectors = |sid: &String| self.departure(sid).is_some_and(Departure::is_vectors);
        let sid = self.take_sid(&mut parts).filter(is_vectors);

        let gates = one_of.iter().filter_map(|sequence| match &sequence[..] {
            [gate @ Name::Exact(name)] if !parse::is_airway(name) => Some((gate, name)),
            _ => None,
        });
        let routes = gates.filter_map(|(gate, name)| {
            let mut last = navdata.position(name, Some(from))?;
            let mut length = from.distance(last);
            let is_behind = |part: &Part| match &part.name {
                Some(Name::Exact(name)) if parse::is_airway(name) => false,
                Some(Name::Exact(name)) => {
                    let place = navdata.position(name, Some(last));
                    place.is_none_or(|place| from.distance(place) > length)
                }
                // the STAR
                Some(Name::Procedure(_)) => true,
                None => false,
            };
            let first = parts.iter().position(is_behind);
            let first = first.unwrap_or(parts.len());

            let names = parts[first..].iter().filter_map(|part| match &part.name {
                Some(Name::Exact(name)) => Some(name),
                _ => None,
            });
            let mut is_known = false;
            for name in names {
                if let Some(place) = navdata.position(name, Some(last)) {
                    length += last.distance(place);
                    (last, is_known) = (place, true);
                }
            }
            length += to.map_or(0.0, |to| last.distance(to));
            (is_known || to.is_some()).then_some((gate, first, length))
        });
        let (gate, first, _) = routes.min_by(|a, b| a.2.total_cmp(&b.2))?;
        let sid = sid.map(Name::Procedure);
        parts.splice(
            ..first,
            sid.iter().chain([gate]).map(|name| self.part(name)),
        );
        Some(parts)
    }

    /// The one SID that fits. What stays of the filed route after it is left in
    /// `parts`, also when none fits.
    fn new_sid<'a>(
        &self,
        flight: &Flight,
        judges: &[Judge<'a>],
        parts: &mut Vec<Part>,
    ) -> Option<&'a str> {
        let accepted = accepted_sids(judges);
        let is_point =
            |sid: &str, name: &str| self.departure(sid).is_some_and(|sid| sid.has_point(name));
        let corridors = { self.airports.get(&flight.departure) }.map(|a| &a.dep_corridors);
        let is_gate = |sid: &str, name: &str| {
            let corridor = corridors.and_then(|corridors| corridors.get(sid));
            corridor.is_some_and(|corridor| corridor.gates.iter().any(|gate| gate == name))
        };

        // the airports of a TRACON share its gates, but only the largest has corridors
        let all_corridors = || { self.airports.values() }.flat_map(|a| &a.dep_corridors);
        let passes_gate = |sid: &str, name: &str| {
            corridors.is_none()
                && all_corridors().any(|(corridor, info)| {
                    info.gates.iter().any(|gate| gate == name) && is_point(sid, corridor)
                })
        };

        let taken = self.take_sid(parts);
        loop {
            let (index, fix) = first_fix(parts)?;
            parts.drain(..index);
            let fits = |sid: &&&str| fix != "DEN" && (is_gate(sid, &fix) || is_point(sid, &fix));
            let mut fitting: Vec<&&str> = accepted.iter().filter(fits).collect();
            if fitting.is_empty() {
                fitting.extend(accepted.iter().filter(|sid| passes_gate(sid, &fix)));
            }
            match fitting[..] {
                [sid] => return Some(*sid),
                _ if taken.as_ref().is_some_and(|taken| is_point(taken, &fix)) => parts.remove(0),
                _ => return None,
            };
        }
    }

    /// The rule's `fallback` for the start, and the rest of the route after it.
    fn fallback_start(
        &self,
        flight: &Flight,
        judge: &Judge,
        mut parts: Vec<Part>,
    ) -> Option<Vec<Part>> {
        let next = first_fix(&parts);
        if next.as_ref().is_some_and(|(_, fix)| parse::is_airway(fix)) {
            return None;
        }
        let start = self.shortest(judge, || {
            let navdata = self.navdata.as_ref()?;
            let from = navdata.airport(&flight.departure)?;
            let next = fixes(&parts).find_map(|fix| navdata.position(fix, Some(from)));
            Some((from, next.or_else(|| navdata.airport(&flight.arrival))?))
        })?;
        let filed = { parts.iter() }.position(|part| part.name.as_ref() == start.last());
        let rest = match (filed, next) {
            (Some(last), _) => last + 1,
            (None, Some((next, _))) => next,
            (None, None) => 0,
        };
        parts.splice(..rest, self.parts(start));
        Some(parts)
    }

    /// The route with the rule's `fallback` that makes it the shortest: before what is
    /// left of the filed route, or at its end.
    fn over_a_fallback(
        &self,
        flight: &Flight,
        judge: &Judge,
        star: Option<&Name>,
        parts: &[Part],
    ) -> Option<Vec<Part>> {
        let navdata = self.navdata.as_ref()?;
        let from = navdata.airport(&flight.departure)?;
        let to = navdata.airport(&flight.arrival)?;
        let to_go = |name: &Name| {
            let Name::Exact(fix) = name else {
                return None;
            };
            Some(navdata.position(fix, Some(to))?.distance(to))
        };
        let marks = flight.marks(judge.requirement);
        let is_star = |part: &Part| star.is_some() && part.name.as_ref() == star;
        let way_out = self.way_out(parts);
        // Where the filed route is nearer to the arrival than this. The data has every
        // fix around ZDV, so one it doesn't have, after one it has, is beyond, unless
        // the route comes back from it.
        let nearer_than = |length: f64, parts: &[Part]| {
            let is_nearer = |part: &Part| {
                let left = part.name.as_ref().and_then(to_go);
                let is_nearer = left.map(|left| left < length);
                is_nearer.or(is_star(part).then_some(true))
            };
            let is_fix = |name: &Name| matches!(name, Name::Exact(_)) && !is_airway(name);
            let is_beyond = |index: usize| {
                let (before, rest) = parts.split_at(index);
                let is_around_zdv = way_out > 0 || before.iter().any(|p| is_nearer(p).is_some());
                let is_fix = rest[0].name.as_ref().is_some_and(is_fix);
                is_fix && is_around_zdv && rest.iter().find_map(is_nearer).unwrap_or(true)
            };
            (0..parts.len())
                .position(|index| is_nearer(&parts[index]).unwrap_or_else(|| is_beyond(index)))
                .unwrap_or(parts.len())
        };

        let routes = judge.rule.fallback.iter().filter_map(|names| {
            let (first, last) = (names.first()?, names.last()?);
            let at = |name| { parts.iter() }.rposition(|part| part.name.as_ref() == Some(name));
            let filed = at(first);
            let (mut end, least) = match filed {
                Some(index) => (index, 0),
                None => (nearer_than(to_go(first)?, parts).max(way_out), way_out),
            };
            let is_marked = |part: &Part| part.place.as_ref().is_some_and(|p| marks.contains(p));
            // an airway keeps its end where that is the filed fix
            let is_in_the_way = |part: &Part| {
                let is_lost = || part.name.as_ref().is_some_and(is_airway);
                let is_before_star = || star.is_some() && is_marked(part);
                part.is_direct() || (filed.is_none() && (is_lost() || is_before_star()))
            };
            while end > least && is_in_the_way(&parts[end - 1]) {
                end -= 1;
            }
            let rest = match (last, at(last)) {
                (Name::Procedure(_), _) => parts.len(),
                (_, Some(index)) => index + 1,
                (_, None) => nearer_than(to_go(last)?, parts),
            };
            let rest = &parts[rest.max(end)..];
            let route = [&parts[..end], &self.parts(names), rest].concat();

            let (mut length, mut previous) = (0.0, from);
            for fix in fixes(&route) {
                if let Some(place) = navdata.position(fix, Some(previous)) {
                    length += previous.distance(place);
                    previous = place;
                }
            }
            Some((length + previous.distance(to), route))
        });
        let shortest = routes.min_by(|a, b| a.0.total_cmp(&b.0));
        shortest.map(|(_, route)| route)
    }

    /// The rule's `fallback` that makes the way between two places the shortest. A
    /// single one needs no places.
    fn shortest<'a>(
        &self,
        judge: &Judge<'a>,
        places: impl Fn() -> Option<(Position, Position)>,
    ) -> Option<&'a [Name]> {
        if let [only] = &judge.rule.fallback[..] {
            return Some(only);
        }
        let navdata = self.navdata.as_ref()?;
        let (from, to) = places()?;
        let length = |names: &[Name]| {
            let (mut length, mut last) = (0.0, from);
            for name in names {
                if let Name::Exact(fix) = name {
                    let place = navdata.position(fix, Some(last))?;
                    length += last.distance(place);
                    last = place;
                }
            }
            Some(length + last.distance(to))
        };
        let lengths =
            { judge.rule.fallback.iter() }.filter_map(|names| Some((&names[..], length(names)?)));
        let shortest = lengths.min_by(|a, b| a.1.total_cmp(&b.1));
        shortest.map(|(names, _)| names)
    }

    /// The SID, the point where it ends or one of its transitions, and the rest of
    /// the route. Or the transitions to choose from.
    fn with_transition(
        &self,
        sid: &str,
        mut parts: Vec<Part>,
        departure: &str,
    ) -> Result<Vec<Part>, String> {
        let sid_part = self.part(&Name::Procedure(sid.to_string()));
        let Some(new) = self.departure(sid) else {
            return Err(format!("{} first", sid_part.text));
        };
        let (end, passed) = match new.path.split_last() {
            Some((end, passed)) => (Some(end), passed),
            None => (None, &[][..]),
        };
        while let Some((index, fix)) = first_fix(&parts)
            && passed.contains(&fix)
        {
            parts.drain(..=index);
        }
        let first = first_fix(&parts).map(|(index, fix)| {
            parts.drain(..index);
            fix
        });
        let has_first =
            |points: &Vec<String>| first.as_ref().is_some_and(|first| points.contains(first));
        let transitions = new.transitions.iter();
        let transitions = transitions.filter(|(_, points)| has_first(points));
        let mut transitions: Vec<&String> = transitions.map(|(name, _)| name).collect();

        // the point after the SID, and how many of the parts it takes the place of
        let filed = |index: usize| (parts[index].clone(), index + 1);
        let added = |fix: &String| self.part(&Name::Exact(fix.clone()));
        let is_airway = |fix: Option<&String>| fix.is_some_and(|fix| parse::is_airway(fix));
        let point = last_on_a_transition(&parts, new)
            .or((end.is_some() && first.as_ref() == end).then_some(0))
            .map(filed)
            .or_else(|| {
                let [transition] = transitions[..] else {
                    return None;
                };
                let name = Some(Name::Exact(transition.clone()));
                if let Some(index) = parts.iter().position(|part| part.name == name) {
                    return Some(filed(index));
                }
                let next = first_fix(&parts[1..]).map(|(_, fix)| fix);
                (!is_airway(next.as_ref())).then(|| (added(transition), 1))
            })
            .or_else(|| {
                let before = first.as_ref();
                let before = before.and_then(|first| self.before(first, new, departure));
                let point = before.or(end).filter(|_| !is_airway(first.as_ref()));
                point.map(|point| (added(point), 0))
            });
        let Some((point, count)) = point else {
            if transitions.is_empty() {
                transitions = new.transitions.keys().collect();
            }
            return Err(match transitions.is_empty() {
                true => format!("{} first", sid_part.text),
                false => format!("{} with transition {}", sid_part.text, either(&transitions)),
            });
        };
        // without its place in the filed route, so a new end doesn't take it out
        let point = Part {
            place: None,
            ..point
        };
        parts.splice(..count, [sid_part, point]);
        Ok(parts)
    }

    /// The point over which every transition of the airport's SIDs comes to the fix,
    /// if the new SID or a transition of it ends there.
    fn before(&self, fix: &str, new: &Departure, airport: &str) -> Option<&String> {
        let departures = { self.procedures.iter() }.flat_map(|p| p.departures.values());
        let departures = departures.filter(|sid| sid.serves(airport));
        let transitions = departures.flat_map(|sid| sid.transitions.values());
        let before = transitions.filter_map(|points| {
            let at = points.iter().position(|point| point == fix)?;
            let is_end = |point: &&String| {
                Some(*point) == new.path.last() || new.transitions.contains_key(*point)
            };
            Some(points[..at].iter().rev().find(is_end))
        });
        before.unique().exactly_one().ok().flatten()
    }

    fn departure(&self, sid: &str) -> Option<&Departure> {
        self.procedures.as_ref()?.departures.get(sid)
    }

    /// How many of the parts are the SID, with the point where it or its transition
    /// ends.
    fn way_out(&self, parts: &[Part]) -> usize {
        let index = parts.iter().position(|part| part.name.is_some());
        let sid = index.and_then(|index| match &parts[index].name {
            Some(Name::Procedure(sid)) => Some((index + 1, self.departure(sid)?)),
            _ => None,
        });
        let Some((index, sid)) = sid else {
            return 0;
        };
        let rest = &parts[index..];
        let end = first_fix(rest).filter(|(_, fix)| sid.path.last() == Some(fix));
        let last = last_on_a_transition(rest, sid).or(end.map(|(index, _)| index));
        index + last.map_or(0, |last| last + 1)
    }

    fn new_end(&self, flight: &Flight, judge: &Judge, parts: Vec<Part>) -> Option<Vec<Part>> {
        let Requirement::Route { at, one_of } = judge.requirement else {
            return None;
        };
        let ends_with_star = |s: &&Vec<Name>| matches!(s.last(), Some(Name::Procedure(_)));
        let mut one_of = one_of
            .iter()
            .filter(|sequence| *at != At::Anywhere || ends_with_star(sequence))
            .collect::<Vec<_>>();
        let star = { flight.route.star() }.map(|star| Name::Procedure(star.to_string()));
        if one_of.len() > 1 || !judge.rule.fallback.is_empty() {
            one_of.retain(|sequence| star.is_some() && sequence.last() == star.as_ref());
        }
        one_of.retain(|sequence| !sequence.first().is_none_or(is_airway));
        let route = match one_of[..] {
            [sequence] => self.with_end(flight, judge, sequence, star.as_ref(), parts.clone()),
            _ => None,
        };
        route.or_else(|| self.over_a_fallback(flight, judge, star.as_ref(), &parts))
    }

    /// The route with the sequence at its end, if no airway loses its own end.
    fn with_end(
        &self,
        flight: &Flight,
        judge: &Judge,
        sequence: &[Name],
        star: Option<&Name>,
        mut parts: Vec<Part>,
    ) -> Option<Vec<Part>> {
        let first = { parts.iter() }.rposition(|part| part.name.as_ref() == sequence.first());
        if let Some(first) = first {
            parts.truncate(first);
        } else if star.is_some() {
            let marks = flight.marks(judge.requirement);
            let is_marked = |part: &Part| part.place.as_ref().is_some_and(|p| marks.contains(p));
            let star = parts.iter().rposition(|part| part.name.as_ref() == star)?;
            parts.truncate(star);
            let way_out = self.way_out(&parts);
            let is_in_the_way = |part: &Part| part.is_direct() || is_marked(part);
            while parts.len() > way_out && parts.last().is_some_and(is_in_the_way) {
                parts.pop();
            }
        }
        while parts.last().is_some_and(Part::is_direct) {
            parts.pop();
        }
        let before = parts.iter().rev().find_map(|part| part.name.as_ref());
        if before.is_some_and(is_airway) {
            return None;
        }
        parts.extend(self.parts(sequence));
        Some(parts)
    }

    /// The names a rule writes, a SID or STAR with its current number.
    fn parts(&self, names: &[Name]) -> Vec<Part> {
        names.iter().map(|name| self.part(name)).collect()
    }

    fn part(&self, name: &Name) -> Part {
        Part {
            text: self.text(name),
            name: Some(name.clone()),
            place: None,
        }
    }

    fn text(&self, name: &Name) -> String {
        let revision = match name {
            Name::Procedure(name) => { self.procedures.as_ref() }.and_then(|p| p.revision(name)),
            Name::Exact(_) => None,
        };
        match (name, revision) {
            (Name::Procedure(name), Some(revision)) => format!("{name}{revision}"),
            _ => name.to_string(),
        }
    }

    /// `PGA BLAID2 or PGS ISHEE2 last`, or `20 SIDs fit` where it accepts more
    /// than three.
    fn accepted(&self, requirement: &Requirement) -> String {
        match requirement {
            Requirement::Route { at, one_of } if one_of.len() > 3 => {
                let is_sid = |names: &&Vec<Name>| matches!(names[..], [Name::Procedure(_)]);
                match one_of.iter().filter(is_sid).count() {
                    // with a few fixes that need none
                    sids @ 2.. if *at == At::Start => format!("{sids} SIDs fit"),
                    _ => format!("{} routes fit", one_of.len()),
                }
            }
            _ => expected(requirement, &|name| self.text(name)),
        }
    }
}

/// The route a rule offers to every flight it is for.
fn whole_route<'a>(judge: &Judge<'a>) -> Option<&'a [Name]> {
    match (&judge.rule.suggest, judge.requirement) {
        (Some(route), _) => Some(route),
        (
            None,
            Requirement::Route {
                at: At::Whole,
                one_of,
            },
        ) => match &one_of[..] {
            [route] => Some(route),
            _ => None,
        },
        _ => None,
    }
}

/// Whether the rule is about the way out of an area, wherever the flight goes.
fn is_about_the_way_out(judge: &Judge) -> bool {
    at(judge.requirement) == Some(At::Anywhere) && !names_arrival(&judge.rule.applies)
}

fn at(requirement: &Requirement) -> Option<At> {
    match requirement {
        Requirement::Route { at, .. } => Some(*at),
        Requirement::Altitude { .. } => None,
    }
}

/// The start before the end, and then the rest.
fn place(judge: &Judge) -> u8 {
    match at(judge.requirement) {
        Some(At::Start) => 0,
        Some(At::End | At::Anywhere) => 1,
        Some(At::Whole) | None => 2,
    }
}

/// How many sequences it accepts.
fn count(requirement: &Requirement) -> usize {
    match requirement {
        Requirement::Route { one_of, .. } => one_of.len(),
        Requirement::Altitude { .. } => 0,
    }
}

/// The SIDs every judging rule on the start accepts. A preference that leaves
/// none doesn't count.
fn accepted_sids<'a>(judges: &[Judge<'a>]) -> BTreeSet<&'a str> {
    let is_preference = |judge: &&Judge| judge.rule.level == Level::Preferred;
    let mut accepted: Option<BTreeSet<&str>> = None;
    for judge in judges.iter().sorted_by_key(is_preference) {
        let Requirement::Route {
            at: At::Start,
            one_of,
        } = judge.requirement
        else {
            continue;
        };
        let sids = one_of.iter().filter_map(|sequence| match &sequence[0] {
            Name::Procedure(sid) => Some(sid.as_str()),
            Name::Exact(_) => None,
        });
        let sids: BTreeSet<&str> = sids.collect();
        accepted = Some(match accepted {
            None => sids,
            Some(before) => {
                let left: BTreeSet<&str> = before.intersection(&sids).copied().collect();
                match left.is_empty() && is_preference(&judge) {
                    true => before,
                    false => left,
                }
            }
        });
    }
    accepted.unwrap_or_default()
}

fn is_airway(name: &Name) -> bool {
    matches!(name, Name::Exact(name) if parse::is_airway(name))
}

/// The fixes and airways among the parts.
fn fixes(parts: &[Part]) -> impl DoubleEndedIterator<Item = &str> {
    parts.iter().filter_map(|part| match &part.name {
        Some(Name::Exact(name)) => Some(name.as_str()),
        _ => None,
    })
}

/// The first name with its index, if it isn't a procedure.
fn first_fix(parts: &[Part]) -> Option<(usize, String)> {
    let index = parts.iter().position(|part| part.name.is_some())?;
    match &parts[index].name {
        Some(Name::Exact(name)) => Some((index, name.clone())),
        _ => None,
    }
}

/// Of the first fixes, with at most `DCT` between them: the index of the last one
/// up to which they are on one transition of the SID, which ends there.
fn last_on_a_transition(parts: &[Part], sid: &Departure) -> Option<usize> {
    let fixes = parts
        .iter()
        .enumerate()
        .filter(|(_, part)| !part.is_direct());
    let fixes: Vec<(usize, &String)> = fixes
        .map_while(|(index, part)| match &part.name {
            Some(Name::Exact(name)) => Some((index, name)),
            _ => None,
        })
        .collect();
    let are_on = |points: &Vec<String>, fixes: &[(usize, &String)]| {
        let mut points = points.iter();
        fixes
            .iter()
            .all(|(_, fix)| points.any(|point| point == *fix))
    };
    let ends_with = |fixes: &[(usize, &String)]| {
        let last = fixes.last().map(|(_, fix)| *fix);
        let mut transitions = sid.transitions.values();
        transitions.any(|points| points.last() == last && are_on(points, fixes))
    };
    let count = (1..=fixes.len())
        .rev()
        .find(|count| ends_with(&fixes[..*count]))?;
    Some(fixes[count - 1].0)
}

/// The way as filed, without the airports at its ends.
fn filed_parts(flight: &Flight) -> Vec<Part> {
    let parts = flight.route.parts.iter().filter(|part| !part.is_extra);
    let parts = parts.map(|part| {
        let name = part.name.map(|index| &flight.route.names[index]);
        Part {
            text: part.text.clone(),
            name: name.map(|name| name.name.clone()),
            place: name.map(|name| name.place.clone()),
        }
    });
    parts.collect()
}

/// The suggestion, with the parts marked that are not in the filed route: those
/// not in the longest common subsequence.
fn suggestion(filed: &[parse::Part], mut parts: Vec<Part>) -> Suggestion {
    // `DCT` led to an airport that is not in the route; alone it is all of it
    while parts.len() > 1 && parts.last().is_some_and(Part::is_direct) {
        parts.pop();
    }
    let first = parts.iter().position(|part| !part.is_direct());
    parts.drain(..first.unwrap_or(0));

    let mut common = vec![vec![0; parts.len() + 1]; filed.len() + 1];
    for (old, new) in (0..filed.len()).cartesian_product(0..parts.len()) {
        // from the end on
        let (old, new) = (filed.len() - 1 - old, parts.len() - 1 - new);
        common[old][new] = if filed[old].text == parts[new].text {
            common[old + 1][new + 1] + 1
        } else {
            common[old + 1][new].max(common[old][new + 1])
        };
    }
    let mut changed = vec![true; parts.len()];
    // where a filed name is gone: before which part
    let mut gone = Vec::new();
    let (mut old, mut new) = (0, 0);
    while old < filed.len() {
        if new < parts.len() && filed[old].text == parts[new].text {
            changed[new] = false;
            (old, new) = (old + 1, new + 1);
        } else if new == parts.len() || common[old + 1][new] >= common[old][new + 1] {
            gone.extend(filed[old].name.map(|_| new));
            old += 1;
        } else {
            new += 1;
        }
    }

    let is_name: Vec<bool> = parts.iter().map(|part| !part.is_direct()).collect();
    let new = changed.iter().positions(|changed| *changed);
    let differs = new.map(|part| part..part + 1);
    let shown = excerpt(&is_name, differs.chain(gone.into_iter().map(|at| at..at)));
    let part = |index: usize| SuggestedPart {
        text: parts[index].text.clone(),
        changed: changed[index],
    };
    let left_out = || SuggestedPart {
        text: LEFT_OUT.to_string(),
        changed: false,
    };
    let mut shown_parts = Vec::new();
    let mut at = 0;
    for range in shown {
        shown_parts.extend((range.start > at).then(left_out));
        shown_parts.extend(range.clone().map(part));
        at = range.end;
    }
    shown_parts.extend((at < parts.len()).then(left_out));
    Suggestion {
        route: parts.iter().map(|part| &part.text).join(" "),
        revision_known: !parts.iter().any(Part::has_no_revision),
        parts: shown_parts,
    }
}
