//! What live-instance reconciliation costs an update — the measurement
//! RFC 0014 §13.6 asks for before the release that ships it (#429).
//!
//! After every update the runtime reads the whole report and compares it with
//! the previous one (`LiveInstances::update`), so the cost follows the
//! occupancies a state holds, and not the ones an update removed. Each group
//! below is one of the shapes §13.6 names:
//!
//! - `unchanged` — a collection an update leaves alone, by its size. Size 0 is
//!   what an application that composes nothing pays.
//! - `nested` — one row inside another, by depth. A path is copied at every
//!   level, so depth costs more than the same number of rows side by side.
//! - `shared_slot` — one occupied slot reported through two boundaries.
//! - `flood` — a thousand small messages to one row, over a collection of the
//!   given size.
//! - `mass_removal` — every row leaving in one update.
//! - `tail` — the p99 of one update, and of a batch of 1,024, over a state
//!   that composes nothing. Criterion reports no percentile, so these two are
//!   timed and printed here.
//!
//! `unchanged` and `flood` also time `reduce` alone, and the difference
//! between the two is the reconciliation.
//!
//! Neither this file nor CI asserts a number. RFC 0014 §13.6 states the
//! budget each shape is read against, and on which machines.
//!
//! Run with `cargo bench --bench reconcile --features bench-internals`.

use std::env;
use std::hint::black_box;
use std::iter;
use std::time::{Duration, Instant};

use criterion::{BatchSize, BenchmarkId, Criterion, Throughput, criterion_group};
use tears::ReconcileProbe;
use tears::prelude::*;
use tears::reducer::{Keyed, Reducer, ReducerExt, Slot};

/// Collection sizes the per-row shapes are measured at.
const SIZES: [u32; 5] = [0, 8, 64, 512, 4096];

/// Depths the nested shape is measured at.
const DEPTHS: [usize; 4] = [1, 4, 16, 64];

/// Messages one `flood` iteration sends.
const FLOOD: u32 = 1_000;

/// Updates one `tail/batch` sample runs: the batch cap RFC 0006 §5.3 pins.
const BATCH: usize = 1_024;

/// Samples each `tail` row takes.
const TAIL_SAMPLES: usize = 20_000;

struct Row;

impl Reducer for Row {
    type State = u64;
    type Message = ();

    fn reduce(&self, count: &mut u64, (): ()) -> Command<()> {
        *count = count.wrapping_add(1);
        Command::none()
    }

    fn instances(&self, _count: &u64, _out: &mut Instances<'_>) {}
}

struct Table {
    rows: Keyed<u32, u64>,
}

impl Table {
    fn with_rows(size: u32) -> Self {
        Self {
            rows: (0..size).map(|key| (key, 0)).collect(),
        }
    }
}

enum TableMsg {
    /// Changes nothing.
    Noop,
    /// Removes every row.
    Clear,
    Row(u32, ()),
}

struct TableRoot;

impl Reducer for TableRoot {
    type State = Table;
    type Message = TableMsg;

    fn reduce(&self, table: &mut Table, msg: TableMsg) -> Command<TableMsg> {
        if matches!(msg, TableMsg::Clear) {
            table.rows = Keyed::new();
        }
        Command::none()
    }

    fn instances(&self, _table: &Table, _out: &mut Instances<'_>) {}
}

fn table_stack() -> impl Reducer<State = Table, Message = TableMsg> {
    TableRoot.for_each(
        Row,
        |table: &Table| &table.rows,
        |table: &mut Table| &mut table.rows,
        |msg| match msg {
            TableMsg::Row(key, row) => Ok((key, row)),
            other => Err(other),
        },
        TableMsg::Row,
    )
}

/// A row that holds rows of its own type.
struct Node {
    children: Keyed<u8, Self>,
}

impl Node {
    /// A chain of `depth` occupancies, each inside the one before.
    fn chain(depth: usize) -> Self {
        (0..depth).fold(
            Self {
                children: Keyed::new(),
            },
            |inner, _| Self {
                children: iter::once((0, inner)).collect(),
            },
        )
    }
}

struct Tree;

impl Reducer for Tree {
    type State = Node;
    type Message = ();

    fn reduce(&self, _node: &mut Node, (): ()) -> Command<()> {
        Command::none()
    }

    fn instances(&self, node: &Node, out: &mut Instances<'_>) {
        out.keyed(&node.children, |child, out| self.instances(child, out));
    }
}

struct Pane {
    slot: Slot<u64>,
}

struct PaneRoot;

impl Reducer for PaneRoot {
    type State = Pane;
    type Message = ();

    fn reduce(&self, _pane: &mut Pane, (): ()) -> Command<()> {
        Command::none()
    }

    fn instances(&self, _pane: &Pane, _out: &mut Instances<'_>) {}
}

fn pane_stack() -> impl Reducer<State = Pane, Message = ()> {
    let slot: fn(&Pane) -> &Slot<u64> = |pane| &pane.slot;
    let slot_mut: fn(&mut Pane) -> &mut Slot<u64> = |pane| &mut pane.slot;
    PaneRoot
        .presented(Row, "left", slot, slot_mut, Err, |()| ())
        .presented(Row, "right", slot, slot_mut, Err, |()| ())
}

fn bench_unchanged(criterion: &mut Criterion) {
    let mut group = criterion.benchmark_group("unchanged");
    for size in SIZES {
        let mut probe = ReconcileProbe::new(table_stack(), Table::with_rows(size));
        group.bench_with_input(BenchmarkId::new("update", size), &size, |b, _| {
            b.iter(|| black_box(probe.update(TableMsg::Noop)));
        });
        group.bench_with_input(BenchmarkId::new("reduce_only", size), &size, |b, _| {
            b.iter(|| black_box(probe.reduce_only(TableMsg::Noop)));
        });
    }
    group.finish();
}

fn bench_nested(criterion: &mut Criterion) {
    let mut group = criterion.benchmark_group("nested");
    for depth in DEPTHS {
        let mut probe = ReconcileProbe::new(Tree, Node::chain(depth));
        group.bench_with_input(BenchmarkId::new("update", depth), &depth, |b, _| {
            b.iter(|| black_box(probe.update(())));
        });
    }
    group.finish();
}

fn bench_shared_slot(criterion: &mut Criterion) {
    let mut slot = Slot::empty();
    slot.present(0);
    let mut probe = ReconcileProbe::new(pane_stack(), Pane { slot });
    criterion.bench_function("shared_slot/update", |b| {
        b.iter(|| black_box(probe.update(())));
    });
}

fn bench_flood(criterion: &mut Criterion) {
    let mut group = criterion.benchmark_group("flood");
    group.throughput(Throughput::Elements(u64::from(FLOOD)));
    // A flood addresses a row, so there is no size 0 here.
    for size in SIZES.into_iter().filter(|size| *size > 0) {
        let mut probe = ReconcileProbe::new(table_stack(), Table::with_rows(size));
        group.bench_with_input(BenchmarkId::new("update", size), &size, |b, size| {
            b.iter(|| {
                for message in 0..FLOOD {
                    let _ = black_box(probe.update(TableMsg::Row(message % size, ())));
                }
            });
        });
        group.bench_with_input(BenchmarkId::new("reduce_only", size), &size, |b, size| {
            b.iter(|| {
                for message in 0..FLOOD {
                    let _ = black_box(probe.reduce_only(TableMsg::Row(message % size, ())));
                }
            });
        });
    }
    group.finish();
}

fn bench_mass_removal(criterion: &mut Criterion) {
    let mut group = criterion.benchmark_group("mass_removal");
    for size in SIZES.into_iter().filter(|size| *size > 0) {
        group.bench_with_input(BenchmarkId::new("update", size), &size, |b, size| {
            b.iter_batched_ref(
                || ReconcileProbe::new(table_stack(), Table::with_rows(*size)),
                |probe| black_box(probe.update(TableMsg::Clear)),
                BatchSize::SmallInput,
            );
        });
    }
    group.finish();
}

criterion_group!(
    benches,
    bench_unchanged,
    bench_nested,
    bench_shared_slot,
    bench_flood,
    bench_mass_removal
);

/// The p99 of `samples` timings of `updates` updates that compose nothing.
#[expect(
    clippy::disallowed_methods,
    reason = "times CPU work on the wall clock; no runtime runs here, so tokio's clock has nothing to control"
)]
fn tail(samples: usize, updates: usize) -> Duration {
    let mut probe = ReconcileProbe::new(table_stack(), Table::with_rows(0));
    let mut timings: Vec<Duration> = (0..samples)
        .map(|_| {
            let start = Instant::now();
            for _ in 0..updates {
                let _ = black_box(probe.update(TableMsg::Noop));
            }
            start.elapsed()
        })
        .collect();
    timings.sort_unstable();
    timings[(samples * 99).div_ceil(100) - 1]
}

fn main() {
    benches();
    Criterion::default().configure_from_args().final_summary();

    // `cargo test --bench` and `-- --test` run every shape once, these two
    // included.
    let measuring =
        env::args().any(|arg| arg == "--bench") && !env::args().any(|arg| arg == "--test");
    let samples = if measuring { TAIL_SAMPLES } else { 1 };
    println!("tail/update p99: {:?}", tail(samples, 1));
    println!("tail/batch p99: {:?}", tail(samples, BATCH));
}
