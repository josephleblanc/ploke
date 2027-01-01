//! What waits until more is known, and what it can have decided: M1 in section 8 of `design-inference.md`.
//!
//! There is one list, [`Waiting`], in the order of the code. Goals say what is true whenever it is found, so they are asked
//! first, until nothing more follows. The others are choices: what the compiler did at one place. Each is made again when a
//! type in it has become known, and then as rustc made it, since the types in the end are true.
//!
//! What a choice or goal can have decided is touched by its [`Gap`]. An unknown is withheld as long as one of its gaps is
//! open. So an answer that comes late gives back by itself what it had touched.

use super::*;

/// By its place in [`Unknowns::gaps`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in super::super) struct GapAt(u32);

/// A place where rustc can have decided something that ploke does not know.
struct Gap {
    cause: TypeGap,
    state: GapState,
}

enum GapState {
    /// Nobody asks here again: code that is not read, and each choice that is not made again.
    Final,
    Open {
        touches: Vec<u32>,
        /// Only because of these it is open. Then it is no cause itself, but hands on what they are withheld by.
        rests_on: Vec<u32>,
    },
    /// What was decided here is known now, with all that follows from it.
    Closed,
}

#[derive(Default)]
pub(super) struct Gaps {
    all: Vec<Gap>,
    /// Those that only hand on the gaps of others.
    links: Vec<GapAt>,
    /// The one whose own question is asked now. What it touches itself is no reason against an answer.
    asking: Option<GapAt>,
    /// Those that only hand on that one.
    idle: Vec<GapAt>,
}

impl Gaps {
    fn add(&mut self, cause: TypeGap, state: GapState) -> GapAt {
        self.all.push(Gap { cause, state });
        GapAt(self.all.len() as u32 - 1)
    }

    pub(super) fn add_final(&mut self, cause: TypeGap) -> GapAt {
        self.add(cause, GapState::Final)
    }

    fn add_open(&mut self, cause: TypeGap) -> GapAt {
        let (touches, rests_on) = (Vec::new(), Vec::new());
        self.add(cause, GapState::Open { touches, rests_on })
    }

    fn state(&self, at: GapAt) -> &GapState {
        &self.all[at.0 as usize].state
    }

    fn is_closed(&self, at: GapAt) -> bool {
        matches!(self.state(at), GapState::Closed)
    }

    /// The cause of the first one that is open, besides what comes from the one that is asked now.
    fn cause(&self, all: &[GapAt]) -> Option<&TypeGap> {
        let mut all = all.iter();
        let is_asked = |at: &GapAt| self.asking == Some(*at) || self.idle.contains(at);
        let open = all.find(|at| !self.is_closed(**at) && !is_asked(at))?;
        Some(&self.all[open.0 as usize].cause)
    }

    /// Whether what it hands on comes from a gap that stands for itself and is not `asking`, if `linked` do.
    fn has_ground(
        &self,
        at: GapAt,
        unknowns: &[Unknown],
        linked: &[GapAt],
        asking: Option<GapAt>,
    ) -> bool {
        let GapState::Open { rests_on, .. } = self.state(at) else {
            return false;
        };
        rests_on.iter().any(|number| {
            let mut gaps = unknowns[*number as usize].gaps.iter();
            gaps.any(|own| {
                let is_none = *own == at || self.is_closed(*own) || asking == Some(*own);
                !is_none && (!self.links.contains(own) || linked.contains(own))
            })
        })
    }

    /// The links that come from no gap that stands for itself, besides `asking`. Two goals can name each other, and neither is
    /// a reason for the other one.
    fn groundless(&self, unknowns: &[Unknown], asking: Option<GapAt>) -> Vec<GapAt> {
        let mut left = self.links.clone();
        let mut linked = Vec::new();
        loop {
            let has_ground = |at: &GapAt| self.has_ground(*at, unknowns, &linked, asking);
            let Some(next) = left.iter().position(has_ground) else {
                return left;
            };
            linked.push(left.remove(next));
        }
    }
}

/// Something that is asked again when more is known.
pub(super) struct Waiting<'a> {
    /// Which one it is, in the order of the code.
    number: u32,
    pub(super) site: Rc<CodeSite<'a>>,
    pub(super) what: What,
    gap: Option<GapAt>,
    /// The unknowns in it that were left when it was looked at last, and when that was.
    about: Vec<u32>,
    seen: Option<u32>,
    /// How often the solver was asked, or the choice made.
    asked: usize,
    /// With what a [`Look`] was made last: the types, and the unknowns in them that were withheld.
    with: Option<(Vec<TyAt>, Vec<u32>)>,
}

pub(super) enum What {
    /// It has to hold, and can still say something. Its unknowns are [`OpenId::Code`] and [`Const::Var`], with the numbers of
    /// the body.
    Goal(Goal),
    Convert(Convert),
    Join(Join),
    Look(Look),
}

/// A value of type `from` that stands where one of type `to` is needed.
#[derive(Clone, Copy)]
pub(super) struct Convert {
    /// `None` if the value has no expression.
    of: Option<ExprId>,
    from: TyAt,
    to: TyAt,
    /// Whether rustc did not know `to` at this place. Then nothing but a `!` is converted.
    was_open: bool,
}

/// Values of one place, of which one can be converted to the others or they to it, and that is not known yet.
pub(super) struct Join {
    /// What those before are together.
    found: TyAt,
    values: Vec<ExprId>,
    /// The next ones, in their order.
    left: Vec<(Option<ExprId>, TyAt)>,
    /// What all of them are in the end.
    given: TyAt,
}

/// Why a conversion cannot be made yet, and what it can have decided.
pub(super) struct Contact {
    cause: TypeGap,
    touches: Vec<TyAt>,
}

enum Asks {
    /// Nothing more can be learned from it.
    Done,
    /// More of its unknowns have to be known.
    Again,
}

impl Unknowns<'_> {
    /// Whether something of the code before is looked at again.
    pub(in super::super) fn is_choosing(&self) -> bool {
        self.is_choosing
    }

    /// Why it is withheld. `None` if rustc does not know it either.
    pub(super) fn withheld_by(&self, number: u32) -> Option<&TypeGap> {
        let own = &self.all[number as usize];
        match own.state {
            State::Open => self.gaps.cause(&own.gaps),
            State::Is(..) => None,
        }
    }

    /// Why it is not known, if it stays so.
    pub(super) fn cause(&self, number: u32) -> &TypeGap {
        let own = &self.all[number as usize];
        self.withheld_by(number).unwrap_or(&own.cause)
    }

    fn has_changed(&self, own: &Waiting<'_>) -> bool {
        let mut about = own.about.iter();
        about.any(|number| Some(self.all[*number as usize].changed) > own.seen)
            || own.seen.is_none()
    }
}

impl<'a> Typing<'_, 'a, '_> {
    // ---- Gaps ----

    /// R1: what is open in `ty` can have been decided where `gap` is, and nobody will ask there again.
    ///
    /// If something does ask again, it has a gap of its own. A cause that is copied from another gap is final too: what was
    /// chosen by something that was withheld is not chosen again when that is known.
    pub(in super::super) fn withhold(&mut self, ty: TyAt, gap: &TypeGap) {
        let all = self.unknowns_in(ty);
        self.withhold_all(&all, gap);
    }

    pub(super) fn withhold_all(&mut self, all: &[u32], gap: &TypeGap) {
        let is_final = |typing: &Self, number: u32| {
            let mut gaps = typing.unknowns.all[number as usize].gaps.iter();
            gaps.any(|at| matches!(typing.unknowns.gaps.state(*at), GapState::Final))
        };
        let mut own = None;
        for number in all {
            if !is_final(self, *number) {
                let gaps = &mut self.unknowns.gaps;
                let at = *own.get_or_insert_with(|| gaps.add_final(gap.clone()));
                self.touch(*number, at);
            }
        }
    }

    /// Says that `number` can have been decided at `gap`.
    fn touch(&mut self, number: u32, gap: GapAt) {
        let own = &self.unknowns.all[number as usize];
        if own.state != State::Open || own.gaps.contains(&gap) {
            return;
        }
        self.change(number, |own| own.gaps.push(gap));
        if let GapState::Open { touches, .. } = &mut self.unknowns.gaps.all[gap.0 as usize].state {
            touches.push(number);
        }
        self.unknowns.has_news = true;
    }

    /// What can have decided `from` can have decided `number`.
    pub(in super::super) fn touch_as(&mut self, number: u32, from: u32) {
        for gap in self.unknowns.all[from as usize].gaps.clone() {
            if !self.unknowns.gaps.is_closed(gap) {
                self.touch(number, gap);
            }
        }
    }

    /// Nothing can have been decided there any more that is not known. All that follows from it has to be said before.
    fn close_gap(&mut self, gap: GapAt) {
        let own = &mut self.unknowns.gaps.all[gap.0 as usize].state;
        if let GapState::Open { touches, .. } = std::mem::replace(own, GapState::Closed) {
            for number in touches {
                self.change(number, |_| ());
            }
            self.unknowns.has_news = true;
        }
        self.unknowns.gaps.links.retain(|own| *own != gap);
    }

    /// Closes each gap that only hands on others, if none of these is left.
    fn close_links(&mut self) {
        let gone = self.unknowns.gaps.groundless(&self.unknowns.all, None);
        gone.into_iter().for_each(|gap| self.close_gap(gap));
    }

    /// From now on, the question is that of `gap`. Gives back whose it was.
    fn set_asking(&mut self, gap: Option<GapAt>) -> Option<GapAt> {
        let gaps = &mut self.unknowns.gaps;
        gaps.idle = match gap {
            Some(_) if !gaps.links.is_empty() => {
                let mut idle = gaps.groundless(&self.unknowns.all, gap);
                idle.retain(|own| Some(*own) != gap);
                idle
            }
            _ => Vec::new(),
        };
        std::mem::replace(&mut gaps.asking, gap)
    }

    // ---- The list ----

    pub(super) fn add_waiting(&mut self, what: What) {
        self.unknowns.count += 1;
        self.unknowns.waiting.push(Waiting {
            number: self.unknowns.count,
            site: self.site.clone(),
            what,
            gap: None,
            about: Vec::new(),
            seen: None,
            asked: 0,
            with: None,
        });
        self.unknowns.has_news = true;
    }

    /// Asks the goals until nothing more follows, and then makes each choice that waited for what they said.
    pub(in super::super) fn settle(&mut self) -> Found<()> {
        loop {
            self.settle_goals()?;
            // One choice is made at a time.
            if self.unknowns.is_choosing || !self.choose()? {
                return Ok(());
            }
        }
    }

    fn settle_goals(&mut self) -> Found<()> {
        while std::mem::take(&mut self.unknowns.has_news) {
            let mut kept = Vec::new();
            for mut own in std::mem::take(&mut self.unknowns.waiting) {
                if let What::Goal(goal) = &own.what
                    && self.unknowns.has_changed(&own)
                {
                    let goal = goal.clone();
                    let asking = self.set_asking(own.gap);
                    let found = self.ask(&goal, &mut own);
                    self.set_asking(asking);
                    match found? {
                        Asks::Done => continue,
                        Asks::Again => {
                            let goal = self.with_known(&goal);
                            own.about = self.unknowns_of(&goal);
                            own.what = What::Goal(goal);
                            own.seen = Some(self.unknowns.clock);
                        }
                    }
                }
                kept.push(own);
            }
            // Those that came in between are the last ones.
            kept.append(&mut self.unknowns.waiting);
            self.unknowns.waiting = kept;
            if !self.unknowns.has_news && !self.unknowns.gaps.links.is_empty() {
                self.close_links();
            }
        }
        Ok(())
    }

    fn ask(&mut self, goal: &Goal, own: &mut Waiting<'a>) -> Found<Asks> {
        let holds = match self.ask_solver(&own.site, goal, true)? {
            Some(holds) => {
                own.asked += 1;
                holds
            }
            None => {
                let goal = self.with_known(goal);
                let Some(first) = self.unknowns_of(&goal).first().copied() else {
                    self.close_own(own);
                    return Ok(Asks::Done);
                };
                // All of them are withheld. It still says one of them when another is known, so it hands on why.
                Holds::Maybe {
                    doubts: vec![Doubt::Type(Some(OpenId::Code(first)))],
                    is_early: false,
                }
            }
        };
        let doubts = match holds {
            Holds::Yes => {
                self.close_own(own);
                return Ok(Asks::Done);
            }
            Holds::No => {
                if self.unknowns.fault.is_none() {
                    let goal = self.with_known(goal);
                    self.unknowns.fault = Some(self.impls.text_of_goal(&goal));
                }
                return Ok(Asks::Done);
            }
            // What an `async` block keeps says nothing of the unknowns.
            Holds::Maybe { doubts, .. } if doubts.iter().all(|own| *own == Doubt::Kept) => {
                self.close_own(own);
                return Ok(Asks::Done);
            }
            Holds::Maybe { is_early: true, .. } if own.asked < MAX_ASKED => {
                self.close_own(own);
                return Ok(Asks::Again);
            }
            Holds::Maybe { doubts, .. } => doubts,
        };
        let cause = self.gap_from(&doubts);
        let goal = self.with_known(goal);
        let about = self.unknowns_of(&goal);
        let is_last = own.asked >= MAX_ASKED;
        let is_of_others =
            |doubt: &Doubt| matches!(doubt, Doubt::Type(Some(OpenId::Code(_))) | Doubt::Several);
        let rests_on = match !is_last && doubts.iter().all(is_of_others) {
            true => {
                let withheld = about.iter().copied();
                let withheld = withheld.filter(|at| self.unknowns.withheld_by(*at).is_some());
                withheld.collect()
            }
            false => Vec::new(),
        };
        let gaps = &mut self.unknowns.gaps;
        let gap = match own.gap {
            Some(gap) => gap,
            None => gaps.add_open(TypeGap::Later),
        };
        own.gap = Some(gap);
        gaps.links.retain(|own| *own != gap);
        if !rests_on.is_empty() {
            gaps.links.push(gap);
        }
        let known = &mut gaps.all[gap.0 as usize];
        known.cause = cause;
        if let GapState::Open { rests_on: own, .. } = &mut known.state {
            *own = rests_on;
        }
        about.iter().for_each(|number| self.touch(*number, gap));
        Ok(match is_last {
            true => Asks::Done,
            false => Asks::Again,
        })
    }

    fn close_own(&mut self, own: &mut Waiting<'a>) {
        if let Some(gap) = own.gap.take() {
            self.close_gap(gap);
        }
    }

    /// Makes the first choice again for which more is known than before. Says whether there was one.
    fn choose(&mut self) -> Found<bool> {
        let mut waiting = self.unknowns.waiting.iter();
        let next = waiting.position(|own| match own.what {
            What::Goal(_) => false,
            What::Convert(_) | What::Join(_) | What::Look(_) => self.unknowns.has_changed(own),
        });
        let Some(next) = next else {
            return Ok(false);
        };
        let mut own = self.unknowns.waiting.remove(next);
        self.unknowns.is_choosing = true;
        // This can be in the middle of a conversion that asked for a type.
        let contact = self.unknowns.contact.take();
        let asking = self.set_asking(own.gap);
        if self.is_same_look(&mut own) {
            self.set_asking(asking);
            self.unknowns.is_choosing = false;
            self.unknowns.contact = contact;
            own.seen = Some(self.unknowns.clock);
            self.unknowns.waiting.insert(next, own);
            return Ok(true);
        }
        let site = std::mem::replace(&mut self.site, own.site.clone());
        let is_done = match &mut own.what {
            What::Goal(_) => unreachable!("goals are asked before"),
            What::Convert(convert) => {
                let is_done = self.conversion(convert)?;
                if is_done {
                    self.note_turned(*convert);
                }
                is_done
            }
            What::Join(join) => self.join_late(join)?,
            What::Look(look) => match self.look_again(look)? {
                Ok(()) => true,
                Err(gap) => {
                    self.unknowns.contact = None;
                    self.not_yet(gap, &[]) != Same::Maybe
                }
            },
        };
        self.site = site;
        self.set_asking(asking);
        self.unknowns.is_choosing = false;
        match is_done {
            true => self.close_own(&mut own),
            false => self.keep(own),
        }
        self.unknowns.contact = contact;
        Ok(true)
    }

    /// Whether nothing has changed since the last time that could change the answer.
    fn is_same_look(&mut self, own: &mut Waiting<'a>) -> bool {
        let What::Look(look) = &own.what else {
            return false;
        };
        // What a closure has to be depends on goals too.
        if matches!(look, Look::Closure { .. }) {
            return false;
        }
        let types: Vec<_> = look.about(&self.calls);
        let types: Vec<_> = types.into_iter().map(|ty| self.deep(ty)).collect();
        let mut withheld = Vec::new();
        for ty in &types {
            let mut all = self.unknowns_in(*ty);
            all.retain(|number| self.unknowns.withheld_by(*number).is_some());
            withheld.append(&mut all);
        }
        let with = Some((types, withheld));
        let is_same = own.with == with;
        own.with = with;
        is_same
    }

    /// Waits for what [`Self::not_yet`] said.
    fn wait_for(&mut self, what: What) -> GapAt {
        self.add_waiting(what);
        let mut own = self.unknowns.waiting.pop().expect("it was added above");
        let gap = self.unknowns.gaps.add_open(TypeGap::Later);
        own.gap = Some(gap);
        self.keep(own);
        gap
    }

    /// Looks again when more is known. Until then, `touches` can have been decided there, and `gap` is why.
    pub(in super::super) fn look_later(&mut self, look: Look, gap: TypeGap, touches: &[TyAt]) {
        self.unknowns.contact = None;
        let _ = self.not_yet(gap, touches);
        self.wait_for(What::Look(look));
    }

    fn keep(&mut self, own: Waiting<'a>) {
        let mut own = own;
        let gap = own.gap.expect("each choice that waits has one");
        let contact = self.unknowns.contact.take();
        let Contact { cause, touches } = contact.expect("something stopped the conversion");
        self.unknowns.gaps.all[gap.0 as usize].cause = cause;
        for ty in touches {
            let all = self.unknowns_in(ty);
            all.into_iter().for_each(|number| self.touch(number, gap));
        }
        let types = match &own.what {
            What::Goal(_) => unreachable!("a goal is no choice"),
            What::Convert(own) => vec![own.from, own.to],
            What::Join(own) => own.left.iter().map(|(_, ty)| *ty).take(1).collect(),
            What::Look(own) => own.about(&self.calls),
        };
        let found = match &own.what {
            What::Join(own) => Some(own.found),
            What::Goal(_) | What::Convert(_) | What::Look(_) => None,
        };
        own.about.clear();
        for ty in types.into_iter().chain(found) {
            own.about.extend(self.unknowns_in(ty));
        }
        own.asked += 1;
        own.seen = Some(self.unknowns.clock);
        // If nothing in it can become known, the gap stays open.
        if !own.about.is_empty() && own.asked <= MAX_ASKED {
            let waiting = &mut self.unknowns.waiting;
            let at = waiting.partition_point(|other| other.number < own.number);
            waiting.insert(at, own);
        } else if let What::Join(join) = &own.what {
            self.note_open_join(join, gap);
        }
    }

    // ---- Choices ----

    /// What is converted is not clear because of `cause`, and the types in `touches` can have learned from it.
    pub(super) fn not_yet(&mut self, cause: TypeGap, touches: &[TyAt]) -> Same {
        let own = self.unknowns.contact.get_or_insert_with(|| Contact {
            cause,
            touches: Vec::new(),
        });
        own.touches.extend(touches);
        Same::Maybe
    }

    /// The same where nobody asks again.
    pub(super) fn withhold_contact(&mut self) {
        if let Some(Contact { cause, touches }) = self.unknowns.contact.take() {
            touches.into_iter().for_each(|ty| self.withhold(ty, &cause));
        }
    }

    /// A value of type `from`, that of `of`, stands where one of type `to` is needed (R3).
    pub(in super::super) fn convert_value(
        &mut self,
        of: Option<ExprId>,
        from: TyAt,
        to: TyAt,
    ) -> Found<()> {
        if let Some(id) = of {
            self.note_target(id, to)?;
        }
        let was_open = false;
        let mut own = Convert {
            of,
            from,
            to,
            was_open,
        };
        match self.conversion(&mut own)? {
            true => self.note_turned(own),
            false => {
                self.wait_for(What::Convert(own));
            }
        }
        Ok(())
    }

    /// Says whether it is clear what the compiler does.
    fn conversion(&mut self, own: &mut Convert) -> Found<bool> {
        self.unknowns.contact = None;
        self.known(own.from)?;
        let to = self.known(own.to)?;
        let from = self.head(own.from);
        own.was_open |= self.is_open(to);
        let same = match self.kind(from) {
            Kind::Never => {
                if let Kind::Unknown(number) = self.kind(to) {
                    self.unknowns.never.push(number);
                }
                Same::Yes
            }
            // Into an open type nothing but a `!` is converted (`Coerce::coerce`, `rustc_hir_typeck/src/coercion.rs`), so this
            // waits for the value only.
            _ if own.was_open => match self.is_withheld_type(from) {
                true => self.unclear(from, to),
                false => self.converted_as(from, to),
            },
            _ => self.convert(from, to)?,
        };
        if same == Same::No {
            self.not_converted(from, to);
        }
        Ok(same != Same::Maybe)
    }

    /// What the compiler does with a value that is converted, if it was not known to what when it was noted.
    fn note_turned(&mut self, own: Convert) {
        let Some(id) = own.of else {
            return;
        };
        let Some(Turned::Unclear(gap)) = self.turned.get(&id) else {
            // It was known there.
            return;
        };
        let gap = gap.clone();
        let (from, to) = (self.deep(own.from), self.deep(own.to));
        let turned = match self.kind(from) {
            _ if own.was_open => None,
            Kind::Reference(_) | Kind::Unknown(_) if from == to => Some(Turned::Again(gap)),
            _ => self.turned_into(to),
        };
        match turned {
            Some(turned) => self.turned.insert(id, turned),
            None => self.turned.remove(&id),
        };
    }

    /// One more value of a place. The first one says what the place is if nothing did before. If a later one cannot become
    /// what there is, all the earlier ones become what it is (`FnCtxt::try_find_coercion_lub`).
    pub(in super::super) fn join(
        &mut self,
        all: &mut Joined,
        of: Option<ExprId>,
        ty: TyAt,
    ) -> Found<()> {
        all.count += 1;
        let found = match all.found {
            Some(found) if !all.is_given => found,
            _ => {
                all.found = Some(all.place);
                all.values.extend(of);
                return self.convert_value(of, ty, all.place);
            }
        };
        if let Some(at) = all.waits.and_then(|gap| self.join_at(gap)) {
            self.join_waiting(at, (of, ty))?;
            all.values.extend(of);
            return Ok(());
        }
        self.unknowns.contact = None;
        let next = self.join_two(found, &all.values, (of, ty))?;
        all.found = Some(match next {
            Some(next) => next,
            None => {
                let mut join = Join {
                    found,
                    values: all.values.clone(),
                    left: vec![(of, ty)],
                    given: self.open(),
                };
                let given = join.given;
                if !self.join_as_fixed(&mut join)? {
                    let contact = self.unknowns.contact.as_mut();
                    let contact = contact.expect("something stopped the conversion");
                    contact.touches.push(given);
                    all.waits = Some(self.wait_for(What::Join(join)));
                }
                given
            }
        });
        all.values.extend(of);
        Ok(())
    }

    /// Where the values wait that stopped at `gap`, if they still do.
    fn join_at(&self, gap: GapAt) -> Option<usize> {
        let mut waiting = self.unknowns.waiting.iter();
        waiting.position(|own| matches!(own.what, What::Join(_)) && own.gap == Some(gap))
    }

    /// One more value for those that wait.
    fn join_waiting(&mut self, at: usize, next: (Option<ExprId>, TyAt)) -> Found<()> {
        let mut own = self.unknowns.waiting.remove(at);
        let What::Join(join) = &mut own.what else {
            unreachable!("values wait there");
        };
        join.left.push(next);
        if self.join_as_fixed(join)? {
            self.close_own(&mut own);
            return Ok(());
        }
        let gap = own.gap.expect("each choice that waits has one");
        for number in self.unknowns_in(next.1) {
            self.touch(number, gap);
        }
        self.unknowns.waiting.insert(at, own);
        Ok(())
    }

    /// Whether only a `!` or a value of just this type becomes it, and it becomes nothing else: no `&`, pointer, function, or
    /// struct with an impl of `CoerceUnsized` (`Coerce::coerce`, `rustc_hir_typeck/src/coercion.rs`).
    fn is_fixed(&mut self, ty: TyAt) -> bool {
        let ty = self.head(ty);
        match self.is_unknown(ty) {
            true => self.is_number(ty),
            false => !self.is_convertible(ty),
        }
    }

    /// If one of the values has such a type, all of them have it, whatever the others are and in whatever order they come.
    fn join_as_fixed(&mut self, own: &mut Join) -> Found<bool> {
        let types = own.left.iter().map(|(_, ty)| *ty);
        let mut types = std::iter::once(own.found).chain(types);
        let Some(fixed) = types.find(|ty| self.is_fixed(*ty)) else {
            return Ok(false);
        };
        self.rule = Rule::Converted;
        self.same_or_fault(own.found, fixed);
        let left = std::mem::take(&mut own.left);
        own.values.extend(left.iter().filter_map(|(of, _)| *of));
        for id in &own.values {
            if let Some(Turned::Unclear(_)) = self.turned.get(id) {
                self.turned.remove(id);
            }
        }
        self.same_or_fault(own.given, fixed);
        // Each of them still says what is open in it, as soon as it is known to be no `!`.
        for (_, ty) in left {
            self.convert_value(None, ty, fixed)?;
        }
        Ok(true)
    }

    fn join_late(&mut self, own: &mut Join) -> Found<bool> {
        if self.join_as_fixed(own)? {
            return Ok(true);
        }
        while let Some(next) = own.left.first().copied() {
            self.unknowns.contact = None;
            let Some(found) = self.join_two(own.found, &own.values, next)? else {
                return Ok(false);
            };
            own.found = found;
            own.values.extend(next.0);
            own.left.remove(0);
        }
        self.rule = Rule::Converted;
        self.same_or_fault(own.given, own.found);
        Ok(true)
    }

    /// What the `values`, which are `found` together, are with one more. `None` if that is not clear yet.
    fn join_two(
        &mut self,
        found: TyAt,
        values: &[ExprId],
        (of, ty): (Option<ExprId>, TyAt),
    ) -> Found<Option<TyAt>> {
        if let Some(id) = of {
            self.note_target(id, found)?;
        }
        match self.convert(ty, found)? {
            Same::Yes => return Ok(Some(found)),
            Same::Maybe => return Ok(None),
            Same::No => {}
        }
        self.unknowns.contact = None;
        match self.convert(found, ty)? {
            Same::Yes => {
                // The others became what this one is.
                for own in values {
                    self.turned.insert(*own, Turned::To(ty));
                }
                if let Some(id) = of {
                    self.turned.remove(&id);
                }
                return Ok(Some(ty));
            }
            Same::Maybe => return Ok(None),
            Same::No => {}
        }
        self.unknowns.contact = None;
        let (Kind::Code(_), Kind::Code(_)) = (self.kind(ty), self.kind(found)) else {
            self.not_converted(ty, found);
            return Ok(Some(self.hole(TypeGap::Join)));
        };
        // Two different functions or closures become a pointer.
        let Ty::Code(own) = self.tree(found) else {
            unreachable!("it has this kind");
        };
        let Some(pointer) = own.pointer() else {
            self.note_unclear(values.iter().copied().chain(of), &TypeGap::Join);
            return Ok(Some(self.hole(TypeGap::Join)));
        };
        let pointer = self.keyed(&pointer);
        match self.convert(ty, pointer)? {
            Same::Yes => {}
            Same::Maybe => return Ok(None),
            Same::No => {
                self.not_converted(ty, found);
                return Ok(Some(self.hole(TypeGap::Join)));
            }
        }
        if let Some(turned) = self.turned_into(pointer) {
            for own in values.iter().copied().chain(of) {
                self.turned.insert(own, turned.clone());
            }
        }
        Ok(Some(pointer))
    }

    fn note_unclear(&mut self, values: impl Iterator<Item = ExprId>, gap: &TypeGap) {
        for own in values {
            self.turned.insert(own, Turned::Unclear(gap.clone()));
        }
    }

    // ---- The end ----

    pub(super) fn note_open_joins(&mut self) {
        let waiting = std::mem::take(&mut self.unknowns.waiting);
        for own in &waiting {
            if let (What::Join(join), Some(gap)) = (&own.what, own.gap) {
                self.note_open_join(join, gap);
            }
        }
        self.unknowns.waiting = waiting;
    }

    /// Any of the values of a place can be converted, if it stays open what the place is.
    fn note_open_join(&mut self, own: &Join, gap: GapAt) {
        let cause = self.unknowns.gaps.all[gap.0 as usize].cause.clone();
        let left = own.left.iter().filter_map(|(of, _)| *of);
        self.note_unclear(own.values.iter().copied().chain(left), &cause);
    }

    /// What still waits stays open.
    pub(super) fn end_waiting(&mut self) {
        self.unknowns.waiting.clear();
        self.unknowns.gaps.links.clear();
    }
}
