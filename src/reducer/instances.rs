//! The live-instance report and the reconciliation that reads it (RFC 0014
//! §2.5, INV-RC3/INV-RC3a).
//!
//! A reducer reports the occupancies its state holds through
//! [`Reducer::instances`](super::Reducer::instances) as (qualified path,
//! identity) pairs. After every update, the kernel and the store compare the
//! report with the one before and merge into the command they dispatch for
//! that update one teardown per path that disappeared, except a path under
//! another that disappeared too, which that one's teardown selects.

use std::borrow::Borrow;
use std::cell::Cell;
use std::collections::HashSet;
use std::hash::Hash;

use crate::command::Command;
use crate::structural_key::{ScopePath, StructuralKey};

use super::Reducer;
use super::collection::{InstanceId, Keyed, ScopeValue, Slot};

/// One report: every occupancy a state holds, with the path it is reported
/// under, in the order the reducers reported them.
pub type Report = Vec<(ScopePath, InstanceId)>;

/// What a reducer reports its occupancies through.
///
/// It is append-only and opaque: an implementation can descend under a
/// segment and report the rows of a [`Keyed`] or the occupant of a [`Slot`],
/// and it cannot read or remove what was reported. What it reports must be
/// the collections the state holds: a `Keyed` built inside `instances`
/// carries identities no update has seen, so reporting one tears down every
/// row it stands for on each update.
///
/// What a reducer reports through it is stated on
/// [`Reducer::instances`](super::Reducer::instances).
pub struct Instances<'a> {
    walk: Walk<'a>,
}

/// What a walk over a state's occupancies is for.
enum Walk<'a> {
    /// Building the report. `prefix` is the current path.
    Collect {
        prefix: ScopePath,
        report: &'a mut Report,
    },
    /// Asking whether the report would equal a previous one, which most
    /// updates answer with yes. It erases no segment and builds no path, so
    /// an update that leaves the report alone allocates nothing for it.
    Compare {
        above: Option<&'a Boundary<'a>>,
        comparison: &'a Comparison<'a>,
    },
}

/// One boundary a [`Walk::Compare`] is beneath, and the ones above it.
struct Boundary<'a> {
    above: Option<&'a Self>,
    /// Whether a path's segment is this boundary's.
    is: &'a dyn Fn(&StructuralKey) -> bool,
}

impl Boundary<'_> {
    /// Whether `path` is the path of this boundary, compared from its end.
    fn is_at(&self, path: &ScopePath) -> bool {
        let mut segments = path.segments().iter().rev();
        let mut boundary = Some(self);
        while let Some(at) = boundary {
            if !segments.next().is_some_and(|segment| (at.is)(segment)) {
                return false;
            }
            boundary = at.above;
        }
        segments.next().is_none()
    }
}

/// A walk's progress through the previous report.
struct Comparison<'a> {
    previous: &'a [(ScopePath, InstanceId)],
    /// How many pairs matched, or `None` once one did not.
    matched: Cell<Option<usize>>,
}

impl Comparison<'_> {
    /// Compares the next pair with the one the previous report holds there.
    /// The identity goes first: it is the cheaper half, and the one a
    /// replaced occupancy changes.
    fn advance(&self, boundary: &Boundary<'_>, id: InstanceId) {
        self.matched.set(self.matched.get().and_then(|at| {
            self.previous
                .get(at)
                .is_some_and(|(path, previous)| *previous == id && boundary.is_at(path))
                .then_some(at + 1)
        }));
    }

    /// Whether every pair so far matched.
    const fn holds(&self) -> bool {
        self.matched.get().is_some()
    }
}

impl Instances<'_> {
    /// Reports what `visit` reports, one boundary down, under `seg`.
    ///
    /// This is what a [`scope`](super::ReducerExt::scope) boundary does: it
    /// adds a segment and no occupancy of its own.
    pub fn scoped<Seg>(&mut self, seg: Seg, visit: impl FnOnce(&mut Instances<'_>))
    where
        Seg: Eq + Hash + Send + Sync + 'static,
    {
        match &mut self.walk {
            Walk::Collect { prefix, report } => visit(&mut Instances {
                walk: Walk::Collect {
                    prefix: prefix.child(StructuralKey::new(seg)),
                    report,
                },
            }),
            Walk::Compare { above, comparison } => visit(&mut Instances {
                walk: Walk::Compare {
                    above: Some(&Boundary {
                        above: *above,
                        is: &|segment| segment.is(&seg),
                    }),
                    comparison,
                },
            }),
        }
    }

    /// Reports each row of `rows` under its key, and what `visit` reports
    /// for that row beneath it.
    pub fn keyed<K: ScopeValue, V>(
        &mut self,
        rows: &Keyed<K, V>,
        mut visit: impl FnMut(&V, &mut Instances<'_>),
    ) {
        for (key, value, id) in rows.occupancies() {
            if let Walk::Compare { comparison, .. } = &self.walk
                && !comparison.holds()
            {
                return;
            }
            self.occupy(key, K::clone, id, |out| visit(value, out));
        }
    }

    /// Reports the occupant of `slot`, if there is one, under `seg`, and
    /// what `visit` reports for it beneath it.
    pub fn slot<Seg, S>(
        &mut self,
        seg: Seg,
        slot: &Slot<S>,
        visit: impl FnOnce(&S, &mut Instances<'_>),
    ) where
        Seg: Eq + Hash + Send + Sync + 'static,
    {
        if let Some((value, id)) = slot.occupancy() {
            self.occupy(seg, |seg| seg, id, |out| visit(value, out));
        }
    }

    /// Reports one occupancy under `segment`, then what `visit` reports
    /// beneath it. `own` gives the segment to keep, when one has to be.
    fn occupy<T, Seg>(
        &mut self,
        segment: T,
        own: impl FnOnce(T) -> Seg,
        id: InstanceId,
        visit: impl FnOnce(&mut Instances<'_>),
    ) where
        T: Borrow<Seg>,
        Seg: Eq + Hash + Send + Sync + 'static,
    {
        match &mut self.walk {
            Walk::Collect { prefix, report } => {
                let path = prefix.child(StructuralKey::new(own(segment)));
                report.push((path.clone(), id));
                visit(&mut Instances {
                    walk: Walk::Collect {
                        prefix: path,
                        report,
                    },
                });
            }
            Walk::Compare { above, comparison } => {
                let boundary = Boundary {
                    above: *above,
                    is: &|key| key.is(segment.borrow()),
                };
                comparison.advance(&boundary, id);
                if comparison.holds() {
                    visit(&mut Instances {
                        walk: Walk::Compare {
                            above: Some(&boundary),
                            comparison,
                        },
                    });
                }
            }
        }
    }
}

/// Reads the report `reducer` makes of `state`.
pub fn report<R: Reducer>(reducer: &R, state: &R::State) -> Report {
    let mut report = Report::new();
    reducer.instances(
        state,
        &mut Instances {
            walk: Walk::Collect {
                prefix: ScopePath::empty(),
                report: &mut report,
            },
        },
    );
    report
}

/// Whether the report `reducer` makes of `state` equals `previous`: the same
/// pairs, in the same order.
pub fn reports_again<R: Reducer>(
    reducer: &R,
    state: &R::State,
    previous: &[(ScopePath, InstanceId)],
) -> bool {
    let comparison = Comparison {
        previous,
        matched: Cell::new(Some(0)),
    };
    reducer.instances(
        state,
        &mut Instances {
            walk: Walk::Compare {
                above: None,
                comparison: &comparison,
            },
        },
    );
    comparison.matched.get() == Some(previous.len())
}

/// The previous report, and the comparison against it — the one
/// reconciliation the kernel and the store share (INV-RC3, RFC 0008 INV-T3).
///
/// Its constructor and [`update`](Self::update) are the whole seam: it is
/// built from the first report, and every update a kernel or a store drives
/// runs through `update`, which calls `reduce` and then reads the report
/// itself. So a caller that goes through it can neither begin without a
/// first report, reduce without reconciling, nor compare against a report
/// older than its last completed update.
pub struct LiveInstances {
    previous: Report,
}

impl LiveInstances {
    /// Reads the first report, from the initial state; it tears nothing
    /// down.
    pub fn new<R: Reducer>(reducer: &R, state: &R::State) -> Self {
        Self {
            previous: report(reducer, state),
        }
    }

    /// Runs one update: calls `reduce`, reads the report of the state it
    /// left, and merges into the command `reduce` returned one teardown of
    /// each path whose pair the previous report holds and this one lacks,
    /// skipping a path under another such path, then keeps this report as
    /// the next comparison's baseline.
    ///
    /// The teardowns come in the previous report's order, so one script
    /// yields one sequence.
    ///
    /// It walks every occupancy on every update (RFC 0014 §13.6 budgets the
    /// cost). The first walk only compares; a second one builds the report
    /// when they differ, which `instances` being pure allows.
    pub fn update<R: Reducer>(
        &mut self,
        reducer: &R,
        state: &mut R::State,
        message: R::Message,
    ) -> Command<R::Message> {
        let command = reducer.reduce(state, message);
        if reports_again(reducer, state, &self.previous) {
            return command;
        }
        let report = report(reducer, state);
        let outermost = disappeared_outermost(&self.previous, &report);
        self.previous = report;
        command.with_reconciled_teardowns(outermost)
    }
}

/// The paths one update's reconciliation tears down.
///
/// Its field is private to this module, so the paths can come only from
/// [`disappeared_outermost`], each a reported occupancy's own path: RFC 0013
/// R8's second teardown origin, held to it by the type rather than by review.
pub struct Disappeared(Vec<ScopePath>);

impl Disappeared {
    /// The paths, in the order reconciliation found them.
    pub fn into_paths(self) -> Vec<ScopePath> {
        self.0
    }
}

/// Each path under which `previous` holds a pair `current` lacks, once, at
/// the position of the first such pair, without the paths another of them is
/// a proper prefix of. The sets are consulted for membership only, never
/// iterated, so the order is the report's.
fn disappeared_outermost(previous: &Report, current: &Report) -> Disappeared {
    let present: HashSet<&(ScopePath, InstanceId)> = current.iter().collect();
    let mut gone: HashSet<&[StructuralKey]> = HashSet::new();
    let mut disappeared: Vec<&ScopePath> = Vec::new();
    for pair in previous {
        if !present.contains(pair) && gone.insert(pair.0.segments()) {
            disappeared.push(&pair.0);
        }
    }
    Disappeared(
        disappeared
            .into_iter()
            .filter(|path| {
                let segments = path.segments();
                !(1..segments.len()).any(|len| gone.contains(&segments[..len]))
            })
            .cloned()
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What each call to the collector reports, chosen per case.
    struct Reports;

    struct Shape {
        outer: &'static str,
        rows: Keyed<u8, Slot<()>>,
        first: &'static str,
        slot: Slot<()>,
    }

    type Change = fn(&mut Shape);

    impl Reducer for Reports {
        type State = Shape;
        type Message = Change;

        fn reduce(&self, shape: &mut Shape, change: Change) -> Command<Change> {
            change(shape);
            Command::none()
        }

        fn instances(&self, shape: &Shape, out: &mut Instances<'_>) {
            out.scoped(shape.outer, |out| {
                out.keyed(&shape.rows, |modal, out| {
                    out.scoped("row", |out| out.slot("modal", modal, |(), _| {}));
                });
            });
            out.slot(shape.first, &shape.slot, |(), _| {});
        }
    }

    fn occupied() -> Slot<()> {
        let mut slot = Slot::empty();
        slot.present(());
        slot
    }

    fn shape() -> Shape {
        Shape {
            outer: "outer",
            rows: [(1, occupied()), (2, Slot::empty())].into_iter().collect(),
            first: "slot",
            slot: occupied(),
        }
    }

    // `reports_again` against its definition, building both reports, for a
    // change at each place a pair can differ from the one before it.
    #[test]
    fn comparing_in_place_agrees_with_comparing_two_reports() {
        let cases: [(&str, Change, bool); 11] = [
            ("nothing", |_| {}, true),
            (
                "a key removed that held no row",
                |s| {
                    let _ = s.rows.remove(&9);
                },
                true,
            ),
            ("a last pair gone", |s| s.slot = Slot::empty(), false),
            (
                "a last pair replaced",
                |s| {
                    let _ = s.slot.present(());
                },
                false,
            ),
            (
                "the same occupancy at another path",
                |s| s.first = "moved",
                false,
            ),
            ("a segment above every row", |s| s.outer = "moved", false),
            (
                "a first row gone",
                |s| {
                    let _ = s.rows.remove(&1);
                },
                false,
            ),
            (
                "a last row gone",
                |s| {
                    let _ = s.rows.remove(&2);
                },
                false,
            ),
            (
                "a row added",
                |s| {
                    let _ = s.rows.insert(3, Slot::empty());
                },
                false,
            ),
            (
                "an occupant beneath a row added",
                |s| {
                    if let Some(modal) = s.rows.get_mut(&2) {
                        modal.present(());
                    }
                },
                false,
            ),
            (
                "everything gone",
                |s| {
                    s.rows = Keyed::new();
                    s.slot = Slot::empty();
                },
                false,
            ),
        ];

        for (case, change, same) in cases {
            let mut state = shape();
            let previous = report(&Reports, &state);
            assert_eq!(previous.len(), 4, "two rows, one modal, one slot");

            change(&mut state);

            assert_eq!(report(&Reports, &state) == previous, same, "{case}");
            assert_eq!(reports_again(&Reports, &state, &previous), same, "{case}");
        }
    }

    // A path is compared from its end, so one that only *ends* as the
    // boundary does must not pass for it, nor one the boundary extends.
    #[test]
    fn a_boundary_is_at_its_own_path_and_no_longer_or_shorter_one() {
        let outer = Boundary {
            above: None,
            is: &|key| key.is(&"outer"),
        };
        let row = Boundary {
            above: Some(&outer),
            is: &|key| key.is(&1_u8),
        };
        let at = ScopePath::empty().prefixed(1_u8).prefixed("outer");

        assert!(row.is_at(&at));
        assert!(!row.is_at(&at.prefixed("root")));
        assert!(!row.is_at(&ScopePath::empty().prefixed(1_u8)));
        assert!(!row.is_at(&ScopePath::empty().prefixed(1_u16).prefixed("outer")));
    }
}
