extern crate gravitation;
extern crate rand;

use std::time::Instant;
use gravitation::*;

fn bench(star_count: usize, iterations: usize, rounds: usize) {
    let mut world = World::new(1920, 1080, 1000, 50.0, 20.0);
    let prng_init: (u32, u32, u32, u32) = (1, 2, 3, 4);
    world.add_random_stars(star_count, Some(prng_init));

    // Warm-up
    for _ in 0..10 {
        world.update();
    }

    let mut best = f64::MAX;
    let mut worst = 0.0;
    let mut total_avg = 0.0;

    for _ in 0..rounds {
        let start = Instant::now();
        for _ in 0..iterations {
            world.update();
        }
        let elapsed = start.elapsed();
        let ms = elapsed.as_secs() as f64 * 1000.0
            + elapsed.subsec_nanos() as f64 / 1_000_000.0;
        let per = ms / iterations as f64;

        if per < best { best = per; }
        if per > worst { worst = per; }
        total_avg += per;
    }

    let avg = total_avg / rounds as f64;

    println!(
        "{:>6}  {:>8}  {:>4}  min={:>10.4}ms  avg={:>10.4}ms  max={:>10.4}ms",
        star_count, iterations, rounds, best, avg, worst
    );
}

fn main() {
    println!("Benchmarking World::update()\n");
    println!(
        "{:>6}  {:>8}  {:>4}  {:>16}  {:>16}  {:>16}",
        "Stars", "Iters", "Rnds", "min", "avg", "max"
    );
    println!("{}", "-".repeat(70));

    // (star_count, iterations, rounds)
    let configs = [
        (100,   200, 3),
        (300,   200, 3),
        (500,   100, 3),
        (1000,   50, 3),
        (2000,   20, 3),
        (5000,    5, 3),
    ];

    for &(count, iters, rounds) in &configs {
        bench(count, iters, rounds);
    }
}
