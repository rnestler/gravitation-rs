extern crate gravitation;
extern crate rand;

use std::time::Instant;
use gravitation::*;

fn bench(star_count: usize, iterations: usize) {
    let mut world = World::new(1920, 1080, 1000, 50.0, 20.0);
    let prng_init: (u32, u32, u32, u32) = (1, 2, 3, 4);
    world.add_random_stars(star_count, Some(prng_init));

    // Warm-up so we don't measure one-off allocation costs
    for _ in 0..10 {
        world.update();
    }

    let start = Instant::now();
    for _ in 0..iterations {
        world.update();
    }
    let elapsed = start.elapsed();

    let total_ms = elapsed.as_secs() as f64 * 1000.0
        + elapsed.subsec_nanos() as f64 / 1_000_000.0;
    let per_update_ms = total_ms / iterations as f64;

    println!("{:>6}  {:>8}  {:>12.2} ms  {:>12.4} ms",
             star_count, iterations, total_ms, per_update_ms);
}

fn main() {
    println!("Benchmarking World::update()\n");
    println!("{:>6}  {:>8}  {:>14}  {:>14}",
             "Stars", "Iters", "Total", "Per update");
    println!("{}", "-".repeat(50));

    let counts = [100, 300, 500, 1000, 2000, 5000];
    for &count in &counts {
        let iterations = if count <= 300 {
            1000
        } else if count <= 1000 {
            200
        } else {
            50
        };
        bench(count, iterations);
    }
}
