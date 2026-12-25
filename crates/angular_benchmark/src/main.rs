//! Benchmarks of the compiler's entry points.
//!
//! See `README.md` in this directory for how to run it and compare two
//! versions of the compiler.

#![expect(clippy::print_stdout, reason = "a command line tool")]

mod alloc;
mod bench;
mod corpus;
mod synthetic;

use std::fmt::Write as _;
use std::hash::Hasher as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use bench::{Bench, Output};
use corpus::Input;
use synthetic::Through;

#[global_allocator]
static ALLOCATOR: alloc::CountingAllocator = alloc::CountingAllocator;

/// Enough stack for the deepest input the compiler accepts.
const STACK_SIZE: usize = 64 << 20;

const HELP: &str = "\
Benchmarks of the Angular compiler's entry points

USAGE:
    oxc_angular_benchmark [OPTIONS]

INPUT:
    --project <DIR>     A project whose TypeScript and styles are compiled; may be repeated
    --packages <DIR>    A node_modules, or a pnpm store, holding @angular packages; may be repeated
    --sample <N>        Take every Nth input only
    --filter <TEXT>     Only the benchmarks whose name contains TEXT
    --file <TEXT>       Only the inputs whose path contains TEXT

WHAT TO DO:
    (default)           Time each benchmark and count its allocations
    --scale             Time the synthetic inputs at growing sizes, and give the exponent
    --once              Run each benchmark once, in `measured_region` (for callgrind); with
                        --scale, each synthetic input at 1/N of its largest size (--sample N)
    --snapshot <FILE>   Write a hash of each output to FILE, to compare two versions
    --dump              Print each output (with --filter and --file)

    --iterations <N>    How often to run each benchmark (default 5; the fastest counts)
    --slowest <N>       Also list the N inputs of each benchmark that take longest
    --threads <N>       Also run the inputs on N threads (wall clock)
";

struct Args {
    projects: Vec<PathBuf>,
    packages: Vec<PathBuf>,
    sample: usize,
    filter: Option<String>,
    file: Option<String>,
    scale: bool,
    once: bool,
    snapshot: Option<PathBuf>,
    dump: bool,
    iterations: usize,
    slowest: usize,
    threads: usize,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = pico_args::Arguments::from_env();
    if args.contains(["-h", "--help"]) {
        print!("{HELP}");
        return Ok(());
    }
    let args = Args {
        projects: args.values_from_str("--project")?,
        packages: args.values_from_str("--packages")?,
        sample: args.opt_value_from_str("--sample")?.unwrap_or(1),
        filter: args.opt_value_from_str("--filter")?,
        file: args.opt_value_from_str("--file")?,
        scale: args.contains("--scale"),
        once: args.contains("--once"),
        snapshot: args.opt_value_from_str("--snapshot")?,
        dump: args.contains("--dump"),
        iterations: args.opt_value_from_str("--iterations")?.unwrap_or(5),
        slowest: args.opt_value_from_str("--slowest")?.unwrap_or(0),
        threads: args.opt_value_from_str("--threads")?.unwrap_or(1),
    };
    std::thread::Builder::new()
        .stack_size(STACK_SIZE)
        .spawn(move || run(&args))?
        .join()
        .map_err(|_| "a benchmark panicked".into())
}

fn run(args: &Args) {
    if args.scale {
        scale(args);
        return;
    }
    let mut benches = benches(args);
    if args.snapshot.is_some() || args.dump {
        benches.extend(synthetic_benches(args));
    }
    if let Some(filter) = &args.filter {
        benches.retain(|bench| bench.name.contains(filter));
    }
    if let Some(file) = &args.snapshot {
        snapshot(&benches, file);
    } else if args.dump {
        dump(&benches);
    } else if args.once {
        for bench in &benches {
            measured_region(bench);
        }
    } else {
        time(&benches, args);
    }
}

fn benches(args: &Args) -> Vec<Bench> {
    let sample = |inputs: Vec<Input>| -> Vec<Input> {
        inputs
            .into_iter()
            .step_by(args.sample.max(1))
            .filter(|input| {
                args.file.as_ref().is_none_or(|file| input.path.contains(file.as_str()))
            })
            .collect()
    };
    let mut benches = Vec::new();
    for root in &args.projects {
        // Real paths, as a bundler gives them.
        let root = std::fs::canonicalize(root).unwrap_or_else(|_| root.clone());
        let label = label(&root);
        let inputs = sample(corpus::components(&root)).into();
        benches.extend(bench::project(&label, &root, &inputs));
        benches.extend(bench::stylesheets(&label, &sample(corpus::styles(&root)).into()));
    }
    for root in &args.packages {
        benches
            .extend(bench::packages(sample(corpus::bundles(root)), sample(corpus::typings(root))));
    }
    benches
}

fn label(root: &Path) -> String {
    let parts: Vec<&str> = root.iter().filter_map(|part| part.to_str()).collect();
    parts[parts.len().saturating_sub(2)..].join("-")
}

/// Each shape at two sizes, for the snapshot.
fn synthetic_benches(args: &Args) -> Vec<Bench> {
    if args.sample > 1 {
        return Vec::new();
    }
    synthetic::shapes()
        .into_iter()
        .map(|shape| Bench {
            name: format!("synthetic/{}", shape.name),
            run: runner(shape.through),
            inputs: [shape.input(3), shape.input(40)].into(),
        })
        .collect()
}

fn runner(through: Through) -> Box<dyn Fn(&Input) -> Output + Send + Sync> {
    match through {
        Through::Transform => {
            bench::transform_with(Box::new(|_| oxc_angular_compiler::TransformOptions {
                sourcemap: true,
                emit_class_metadata: true,
                ..bench::plain_options()
            }))
        }
        Through::Link => bench::link_run(true),
        Through::Optimize => bench::optimize_run(true),
        Through::Style => bench::style_run(false, None),
        Through::DtsInject => bench::dts_run(),
    }
}

/// How long this thread has run. On Linux that is its time on a CPU, which a
/// busy machine does not change much; elsewhere, the wall clock.
fn thread_time(since: Instant) -> Duration {
    // The kernel adds up the time at each timer tick, and when asked to
    // schedule.
    std::thread::yield_now();
    std::fs::read_to_string("/proc/thread-self/schedstat")
        .ok()
        .and_then(|stat| stat.split(' ').next()?.parse().ok())
        .map_or_else(|| since.elapsed(), Duration::from_nanos)
}

/// The shortest of `iterations` runs of `work`, in [`thread_time`].
fn fastest(iterations: usize, mut work: impl FnMut()) -> Duration {
    let since = Instant::now();
    std::iter::repeat_with(|| {
        let start = thread_time(since);
        work();
        thread_time(since).saturating_sub(start)
    })
    .take(iterations.max(1))
    .min()
    .unwrap_or_default()
}

/// One pass over a benchmark's inputs, under a name callgrind can find.
#[inline(never)]
#[unsafe(no_mangle)]
extern "Rust" fn measured_region(bench: &Bench) {
    for input in bench.inputs.iter() {
        std::hint::black_box((bench.run)(input));
    }
}

fn time(benches: &[Bench], args: &Args) {
    println!(
        "{:<48} {:>6} {:>9} {:>10} {:>8} {:>11} {:>9} {:>10}",
        "benchmark", "files", "KB", "CPU ms", "MB/s", "allocs/file", "KB/file", "wall ms"
    );
    for bench in benches {
        // The first pass also fills the process-wide caches and gives the
        // allocation counts.
        measured_region(bench);
        let before = alloc::allocated();
        measured_region(bench);
        let after = alloc::allocated();
        let best = fastest(args.iterations, || measured_region(bench));
        let files = bench.inputs.len().max(1) as u64;
        let bytes: usize = bench.inputs.iter().map(Input::bytes).sum();
        #[expect(clippy::cast_precision_loss, reason = "far below 2^52")]
        let megabytes = bytes as f64 / 1e6;
        let parallel = if args.threads > 1 {
            let best = std::iter::repeat_with(|| parallel(bench, args.threads))
                .take(args.iterations.max(1))
                .min()
                .unwrap_or_default();
            format!("{:.2}", best.as_secs_f64() * 1000.0)
        } else {
            String::new()
        };
        println!(
            "{:<48} {:>6} {:>9} {:>10.2} {:>8.1} {:>11} {:>9} {:>10}",
            bench.name,
            bench.inputs.len(),
            bytes / 1024,
            best.as_secs_f64() * 1000.0,
            megabytes / best.as_secs_f64().max(1e-9),
            (after.0 - before.0) / files,
            (after.1 - before.1) / files / 1024,
            parallel,
        );
        for (time, path) in slowest(bench, args) {
            println!("    {:>8.2} ms  {path}", time.as_secs_f64() * 1000.0);
        }
    }
}

/// The inputs of `bench` that take longest, slowest first.
fn slowest<'b>(bench: &'b Bench, args: &Args) -> Vec<(Duration, &'b str)> {
    if args.slowest == 0 {
        return Vec::new();
    }
    let mut times: Vec<_> = bench
        .inputs
        .iter()
        .map(|input| {
            let time = fastest(args.iterations.min(3), || {
                std::hint::black_box((bench.run)(input));
            });
            (time, &*input.path)
        })
        .collect();
    times.sort_unstable_by(|a, b| b.cmp(a));
    times.truncate(args.slowest);
    times
}

/// The inputs on `threads` threads, each taking the next one when it is done,
/// like the binding's worker threads.
fn parallel(bench: &Bench, threads: usize) -> Duration {
    let next = AtomicUsize::new(0);
    let start = Instant::now();
    std::thread::scope(|scope| {
        for _ in 0..threads {
            let thread = std::thread::Builder::new().stack_size(STACK_SIZE);
            let work = || {
                while let Some(input) = bench.inputs.get(next.fetch_add(1, Ordering::Relaxed)) {
                    std::hint::black_box((bench.run)(input));
                }
            };
            thread.spawn_scoped(scope, work).expect("a thread");
        }
    });
    start.elapsed()
}

/// Times each synthetic input at five sizes, each twice the last, and prints
/// the exponent the last doubling suggests: 1 is linear, 2 quadratic.
fn scale(args: &Args) {
    if args.once {
        for shape in synthetic::shapes() {
            if args.filter.as_ref().is_none_or(|filter| shape.name.contains(filter.as_str())) {
                measured_region(&Bench {
                    name: shape.name.to_string(),
                    inputs: [shape.input(shape.largest / args.sample.max(1))].into(),
                    run: runner(shape.through),
                });
            }
        }
        return;
    }
    println!("{:<30} {:>9}  milliseconds at n/16, n/8, n/4, n/2, n", "input", "exponent");
    for shape in synthetic::shapes() {
        if args.filter.as_ref().is_some_and(|filter| !shape.name.contains(filter.as_str())) {
            continue;
        }
        let run = runner(shape.through);
        let mut times = Vec::new();
        for divisor in [16, 8, 4, 2, 1] {
            let input = shape.input(shape.largest / divisor);
            let best = fastest(args.iterations, || {
                std::hint::black_box(run(&input));
            });
            times.push(best.as_secs_f64() * 1000.0);
        }
        let exponent = (times[4] / times[3].max(1e-9)).log2();
        let mut row = String::new();
        for time in &times {
            write!(row, " {time:>9.3}").expect("a String takes it");
        }
        println!("{:<30} {exponent:>9.2} {row}", shape.name);
    }
}

/// One line for each output: the benchmark, the input, and the output's hash
/// and length.
fn snapshot(benches: &[Bench], file: &Path) {
    let mut lines = Vec::new();
    for bench in benches {
        for input in bench.inputs.iter() {
            let text = (bench.run)(input).snapshot();
            let mut hasher = rustc_hash::FxHasher::default();
            hasher.write(text.as_bytes());
            lines.push(format!(
                "{} {} {:016x} {}",
                bench.name,
                input.path,
                hasher.finish(),
                text.len()
            ));
        }
    }
    println!("{} outputs", lines.len());
    lines.push(String::new());
    std::fs::write(file, lines.join("\n")).expect("the snapshot can be written");
}

fn dump(benches: &[Bench]) {
    for bench in benches {
        for input in bench.inputs.iter() {
            println!("=== {} {}", bench.name, input.path);
            println!("{}", (bench.run)(input).snapshot());
        }
    }
}
