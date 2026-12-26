//! Backgrounds that come with the program: `--stealth fire` and others.
//!
//! They are drawn here instead of stored, so they take almost no room in the
//! program and nobody else has rights on them. The first use makes the video
//! in the cache folder. Everything that moves returns to where it was after
//! `SECONDS`, so that nobody sees where the video starts again.

use crate::download::cache_dir;
use crate::video::{Tools, local_path};
use crate::{details, worker};
use anyhow::{Context, Result, ensure};
use rayon::prelude::*;
use std::f32::consts::TAU;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;

/// The size of the videos.
pub const SIZE: (usize, usize) = (2 * WIDTH, 2 * HEIGHT);
/// The size in which the pictures are drawn; FFmpeg doubles it.
const WIDTH: usize = 960;
const HEIGHT: usize = 540;
const RATE: usize = 30;
const SECONDS: usize = 12;
/// Changes when the pictures change, so that nobody keeps the old ones.
const VERSION: u32 = 1;

type Color = [f32; 3];

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Scene {
    Fire,
    Rain,
    Snow,
    Aurora,
}

/// The names for the command line and the window.
pub const SCENES: [(Scene, &str, &str); 4] = [
    (Scene::Fire, "fire", "Fireplace"),
    (Scene::Rain, "rain", "Rain"),
    (Scene::Snow, "snow", "Snow"),
    (Scene::Aurora, "aurora", "Northern lights"),
];

/// The scene with this name, except when there is a file with that name.
pub fn named(path: &Path) -> Option<Scene> {
    let found = SCENES.iter().find(|(_, name, _)| path == Path::new(name))?;
    (!path.exists()).then_some(found.0)
}

/// The background itself, also when it is one of the scenes.
pub fn background(tools: &Tools, path: PathBuf) -> Result<PathBuf> {
    match named(&path) {
        Some(scene) => video(tools, scene),
        None => Ok(path),
    }
}

/// A number from 0 to 1 that looks random but is always the same.
fn chance(a: i32, b: i32, c: i32) -> f32 {
    let mut hash = (a as u32).wrapping_mul(0x9e37_79b1)
        ^ (b as u32).wrapping_mul(0x85eb_ca77)
        ^ (c as u32).wrapping_mul(0xc2b2_ae3d);
    hash = (hash ^ hash >> 15).wrapping_mul(0x2c1b_3c6d);
    hash = (hash ^ hash >> 12).wrapping_mul(0x297a_2d39);
    (hash ^ hash >> 15) as f32 / u32::MAX as f32
}

fn mix(a: f32, b: f32, part: f32) -> f32 {
    a + (b - a) * part
}

fn step(from: f32, to: f32, x: f32) -> f32 {
    let x = ((x - from) / (to - from)).clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// Smooth noise from 0 to 1, which repeats after `every` in `y` and `z`.
fn noise(x: f32, y: f32, z: f32, every: (i32, i32)) -> f32 {
    let (cell, part): (Vec3, Vec3) = {
        let floor = [x.floor(), y.floor(), z.floor()];
        (floor, [x - floor[0], y - floor[1], z - floor[2]])
    };
    let part = part.map(|x| x * x * (3.0 - 2.0 * x));
    let at = |dx: i32, dy: i32, dz: i32| {
        chance(
            cell[0] as i32 + dx,
            (cell[1] as i32 + dy).rem_euclid(every.0),
            (cell[2] as i32 + dz).rem_euclid(every.1),
        )
    };
    let line = |dy, dz| mix(at(0, dy, dz), at(1, dy, dz), part[0]);
    let plane = |dz| mix(line(0, dz), line(1, dz), part[1]);
    mix(plane(0), plane(1), part[2])
}

type Vec3 = [f32; 3];

/// Noise with finer and finer details.
fn clouds(x: f32, y: f32, z: f32, every: (i32, i32), layers: i32) -> f32 {
    let (mut sum, mut weight) = (0.0, 0.5);
    for layer in 0..layers {
        let scale = (1 << layer) as f32;
        let every = (every.0 << layer, every.1);
        // Other layers start elsewhere, or their corners would be visible.
        let x = x * scale + 17.3 * layer as f32;
        sum += weight * noise(x, y * scale, z, every);
        weight *= 0.5;
    }
    sum / (1.0 - 2.0 * weight).max(0.5)
}

/// A colour between the colours of a list with places.
fn blend(list: &[(f32, Color)], at: f32) -> Color {
    let after = list.iter().position(|(place, _)| *place >= at);
    match after {
        Some(0) => list[0].1,
        None => list[list.len() - 1].1,
        Some(next) => {
            let ((from, a), (to, b)) = (list[next - 1], list[next]);
            let part = (at - from) / (to - from);
            std::array::from_fn(|index| mix(a[index], b[index], part))
        }
    }
}

/// Something small and light in the picture.
struct Glow {
    x: f32,
    y: f32,
    /// Half of its width and height.
    size: (f32, f32),
    color: Color,
    /// How much of the edge is soft, from 0 to 1.
    soft: f32,
    /// How far the top is to the right of the bottom.
    slant: f32,
}

/// Adds the lights to the rows that belong to them.
fn shine(picture: &mut [Color], glows: &[Glow]) {
    picture
        .par_chunks_mut(WIDTH * 20)
        .enumerate()
        .for_each(|(chunk, pixels)| {
            let first = chunk * 20;
            let last = first + pixels.len() / WIDTH;
            for glow in glows {
                let (wide, high) = glow.size;
                let rows = (glow.y - high).max(first as f32) as usize
                    ..((glow.y + high).max(0.0) as usize + 1).min(last);
                for row in rows {
                    let dy = (row as f32 - glow.y) / high;
                    let middle = glow.x - glow.slant * dy;
                    let columns = (middle - wide).max(0.0) as usize
                        ..((middle + wide).max(0.0) as usize + 1).min(WIDTH);
                    for column in columns {
                        let dx = (column as f32 - middle) / wide;
                        let far = (dx * dx + dy * dy).sqrt();
                        let light = 1.0 - step(1.0 - glow.soft, 1.0, far);
                        let pixel = &mut pixels[(row - first) * WIDTH + column];
                        for (value, color) in pixel.iter_mut().zip(glow.color) {
                            *value += color * light;
                        }
                    }
                }
            }
        });
}

/// Doubles a picture that has no sharp edges.
fn double(small: &[Color]) -> Vec<Color> {
    let (width, height) = (WIDTH / 2, HEIGHT / 2);
    let mut picture = vec![[0.0; 3]; WIDTH * HEIGHT];
    picture
        .par_chunks_mut(WIDTH)
        .enumerate()
        .for_each(|(row, pixels)| {
            let (top, down) = between(row, height);
            for (column, pixel) in pixels.iter_mut().enumerate() {
                let (left, right) = between(column, width);
                let at = |y: usize, x: usize| small[y * width + x];
                let (a, b) = (at(top.0, left.0), at(top.0, right));
                let (c, d) = (at(down, left.0), at(down, right));
                *pixel = std::array::from_fn(|index| {
                    let upper = mix(a[index], b[index], left.1);
                    mix(upper, mix(c[index], d[index], left.1), top.1)
                });
            }
        });
    picture
}

/// The two pixels of the small picture around a pixel of the large one, and
/// how close the second is.
fn between(at: usize, size: usize) -> ((usize, f32), usize) {
    let place = (at as f32 - 0.5).max(0.0) / 2.0;
    let first = (place as usize).min(size - 1);
    ((first, place - first as f32), (first + 1).min(size - 1))
}

/// Fills the picture from the place of every pixel: `x` from -0.89 to 0.89,
/// `y` from 0 at the bottom to 1.
fn fill((width, height): (usize, usize), color: impl Fn(f32, f32) -> Color + Sync) -> Vec<Color> {
    let mut picture = vec![[0.0; 3]; width * height];
    picture
        .par_chunks_mut(width)
        .enumerate()
        .for_each(|(row, pixels)| {
            let y = 1.0 - (row as f32 + 0.5) / height as f32;
            for (column, pixel) in pixels.iter_mut().enumerate() {
                *pixel = color(across(column, width, height), y);
            }
        });
    picture
}

fn across(column: usize, width: usize, height: usize) -> f32 {
    (column as f32 + 0.5 - width as f32 / 2.0) / height as f32
}

/// `part` goes from 0 to 1 during the video.
fn fire(part: f32) -> Vec<Color> {
    const HEAT: [(f32, Color); 6] = [
        (0.0, [0.035, 0.018, 0.012]),
        (0.22, [0.20, 0.035, 0.010]),
        (0.45, [0.72, 0.16, 0.015]),
        (0.68, [1.0, 0.46, 0.05]),
        (0.88, [1.0, 0.80, 0.28]),
        (1.0, [1.0, 0.95, 0.72]),
    ];
    // Whole rounds of the noise, or the end would not fit the start.
    let rise = part * 16.0;
    let change = part * 8.0;
    let small = fill((WIDTH / 2, HEIGHT / 2), |x, y| {
        let sway = clouds(x * 1.6, y * 1.2 - part * 8.0, change, (8, 8), 2) - 0.5;
        let x = x + sway * 0.34 * y;
        let flames = clouds(x * 4.2, y * 1.9 - rise, change, (16, 8), 5);
        // Tongues that are higher and lower.
        let tongue = noise(x * 3.1 + 40.0, 0.5, change * 1.0, (1, 8));
        let height = (0.42 + 0.50 * tongue) * (1.0 - 0.55 * (x * 1.15).powi(2)).max(0.05);
        let heat = flames * 1.5 + 0.06 - 0.95 * y / height;
        let glow = 0.16 * (-2.6 * y).exp() * (1.0 - 0.5 * x * x);
        blend(&HEAT, step(0.10, 1.22, heat) + glow)
    });
    let mut picture = double(&small);
    let sparks: Vec<_> = (0..46)
        .map(|index| {
            let of = |what| chance(index, what, 7);
            let rounds = 2.0 + (of(0) * 4.0).floor();
            let life = (part * rounds + of(1)).fract();
            let sway = (TAU * (part * rounds + of(2))).sin() * 14.0 * life;
            let fade = (1.0 - life).powi(2) * step(0.0, 0.08, life);
            Glow {
                x: WIDTH as f32 * mix(0.2, 0.8, of(3)) + sway + (of(4) - 0.5) * 220.0 * life,
                y: HEIGHT as f32 * (0.86 - 0.9 * life),
                size: (1.3 + 1.4 * of(5), 1.3 + 1.8 * of(5)),
                color: [1.0 * fade, 0.55 * fade, 0.16 * fade],
                soft: 0.8,
                slant: 0.0,
            }
        })
        .collect();
    shine(&mut picture, &sparks);
    picture
}

/// The dark above a street.
fn street() -> Vec<Color> {
    fill((WIDTH, HEIGHT), |x, y| {
        let mist = clouds(x * 1.6 + 9.0, y * 2.2, 0.0, (64, 4), 4);
        let street = (-((y - 0.34) / 0.20).powi(2)).exp();
        let light = 0.035 + 0.055 * mist + 0.085 * street;
        [light * 0.72, light * 0.92, light * 1.35]
    })
}

/// Lights of a city behind the rain.
fn rain(mut picture: Vec<Color>, part: f32) -> Vec<Color> {
    const LIGHTS: [Color; 6] = [
        [1.0, 0.62, 0.25],
        [1.0, 0.78, 0.48],
        [0.95, 0.22, 0.16],
        [0.25, 0.62, 1.0],
        [0.42, 0.92, 0.80],
        [1.0, 0.86, 0.66],
    ];
    let mut glows = Vec::new();
    for index in 0..64 {
        let of = |what| chance(index, what, 11);
        let color = LIGHTS[(of(0) * 5.99) as usize];
        let near = of(1);
        let turns = 1.0 + (of(2) * 3.0).floor();
        let flicker = 0.85 + 0.15 * (TAU * (part * turns + of(3))).sin();
        let power = flicker * mix(0.10, 0.26, of(4));
        let size = mix(9.0, 34.0, near * near);
        let x = WIDTH as f32 * of(5);
        let y = HEIGHT as f32 * mix(0.66, 0.36 - 0.18 * near, of(6));
        glows.push(Glow {
            x,
            y,
            size: (size, size),
            color: color.map(|value| value * power),
            soft: 0.22,
            slant: 0.0,
        });
        // The same light in the wet street.
        let ripple = 5.0 * (TAU * (part * (turns + 2.0) + of(7))).sin();
        glows.push(Glow {
            x: x + ripple,
            y: HEIGHT as f32 * 0.86 + size * 0.5,
            size: (size * 0.75, 62.0 + size),
            color: color.map(|value| value * power * 0.30),
            soft: 1.0,
            slant: 0.0,
        });
    }
    for index in 0..620 {
        let of = |what| chance(index, what, 13);
        let near = of(0);
        let length = mix(9.0, 34.0, near * near);
        // A whole number of falls, of the height and a little more.
        let rounds = mix(13.0, 25.0, near).round();
        let fall = (part * rounds + of(1)).fract();
        let y = mix(-60.0, HEIGHT as f32 + 60.0, fall);
        let light = mix(0.05, 0.19, near) * mix(0.6, 1.0, of(2));
        glows.push(Glow {
            x: mix(-40.0, WIDTH as f32 + 80.0, of(3)) - 0.10 * y,
            y,
            size: (mix(0.8, 1.35, near), length),
            color: [light * 0.80, light * 0.92, light * 1.08],
            soft: 0.9,
            slant: 0.10 * length,
        });
    }
    shine(&mut picture, &glows);
    picture
}

/// How high the tops of the trees of a row are.
fn trees(x: f32, row: i32, size: f32) -> f32 {
    let place = x / size + 31.0 * row as f32;
    let cell = place.floor() as i32;
    let top = |tree: i32| {
        let of = |what| chance(tree, what, 17 + row);
        let middle = tree as f32 + 0.5 + 0.5 * (of(0) - 0.5);
        let high = mix(1.5, 2.9, of(1));
        let far = (place - middle).abs();
        // Branches make steps in the side.
        let side = high - far * 5.2;
        let branches = (side * 6.0).fract() * 0.22;
        side - branches * step(0.0, 0.25, far)
    };
    (-1..=1).map(|by| top(cell + by)).fold(0.0, f32::max) * size
}

fn forest() -> Vec<Color> {
    const SKY: [(f32, Color); 4] = [
        (0.0, [0.42, 0.50, 0.62]),
        (0.35, [0.30, 0.39, 0.54]),
        (0.7, [0.13, 0.19, 0.33]),
        (1.0, [0.06, 0.09, 0.19]),
    ];
    // From far away to near: the ground, the size and the colour.
    const ROWS: [(f32, f32, Color); 3] = [
        (0.33, 0.055, [0.25, 0.33, 0.45]),
        (0.25, 0.095, [0.14, 0.20, 0.30]),
        (0.13, 0.170, [0.055, 0.085, 0.135]),
    ];
    fill((WIDTH, HEIGHT), |x, y| {
        let mist = clouds(x * 1.3, y * 2.0, 0.0, (64, 4), 4);
        let mut color = blend(&SKY, y).map(|value| value * mix(0.86, 1.14, mist));
        let moon = ((x - 0.48).powi(2) + (y - 0.80).powi(2)).sqrt();
        let light = 0.75 * (1.0 - step(0.045, 0.051, moon)) + 0.20 * (-7.0 * moon).exp();
        color = [color[0] + light, color[1] + light, color[2] + light * 0.94];
        for (row, (ground, size, tree)) in ROWS.into_iter().enumerate() {
            let hill = ground + 0.035 * (x * 2.3 + row as f32 * 2.0).sin();
            let edge = hill + trees(x, row as i32, size) * 0.42;
            let cover = 1.0 - step(edge - 0.004, edge + 0.004, y);
            // Snow lies on the ground below the trees.
            let white = 1.0 - step(hill - 0.05, hill, y);
            let shade = mix(0.55, 0.82, clouds(x * 5.0, y * 9.0, 0.5, (64, 1), 3));
            let ground = [0.62 * shade, 0.72 * shade, 0.90 * shade];
            let bright = mix(1.0, 0.72, row as f32 / 2.0);
            for index in 0..3 {
                let own = mix(tree[index], ground[index] * bright, white);
                color[index] = mix(color[index], own, cover);
            }
        }
        color
    })
}

fn snow(mut picture: Vec<Color>, part: f32) -> Vec<Color> {
    let flakes: Vec<_> = (0..520)
        .map(|index| {
            let of = |what| chance(index, what, 23);
            let near = of(0) * of(0);
            let rounds = mix(1.0, 4.0, near).round();
            let fall = (part * rounds + of(1)).fract();
            let sway = (TAU * (part * (rounds + 1.0) + of(2))).sin() * mix(8.0, 26.0, near);
            let size = mix(1.2, 5.2, near);
            let light = mix(0.55, 0.42, near);
            Glow {
                x: WIDTH as f32 * mix(-0.03, 1.03, of(3)) + sway,
                y: mix(-14.0, HEIGHT as f32 + 14.0, fall),
                size: (size, size),
                color: [light, light, light * 1.04],
                soft: mix(0.6, 1.0, near),
                slant: 0.0,
            }
        })
        .collect();
    shine(&mut picture, &flakes);
    picture
}

/// The light on the mountains; nothing where the sky is.
fn mountains() -> Vec<Color> {
    fill((WIDTH, HEIGHT), |x, y| {
        let ridge = 0.13 + 0.17 * clouds(x * 2.4 + 5.0, 0.5, 0.5, (1, 1), 6);
        let land = 1.0 - step(ridge - 0.003, ridge + 0.003, y);
        let slope = clouds(x * 9.0, y * 12.0, 0.5, (64, 1), 4);
        let rock = 0.012 + 0.055 * step(0.45, 0.8, slope) * (y / ridge.max(0.01));
        // The last number says how much of the sky is behind it.
        [rock * land, rock * 1.25 * land, 1.0 - land]
    })
}

/// What one curtain of light looks like in a column of the picture.
struct Curtain {
    base: f32,
    strength: f32,
    height: f32,
}

fn aurora(mountains: &[Color], part: f32) -> Vec<Color> {
    let round = TAU * part;
    let curtains: Vec<[Curtain; 3]> = (0..WIDTH)
        .into_par_iter()
        .map(|column| {
            let x = across(column, WIDTH, HEIGHT);
            std::array::from_fn(|curtain| {
                let own = curtain as f32;
                let bend = 0.10 * (x * 2.1 + own * 1.9 + round.sin() * 0.55).sin()
                    + 0.045 * (x * 5.3 - own * 2.7 + (round + own).cos() * 0.8).sin();
                // Rays that move along the curtain.
                let place = x * 15.0 + bend * 34.0 + own * 50.0;
                let rays = noise(place, 0.5, part * 12.0, (1, 12)) * 0.6
                    + noise(place * 3.1, 0.5, part * 24.0, (1, 24)) * 0.4;
                let wide = noise(x * 1.7 + own * 9.0, 0.5, part * 4.0, (1, 4));
                Curtain {
                    base: 0.40 + 0.13 * own + bend + 0.10 * x * (own - 1.0),
                    strength: step(0.10, 0.75, wide) * mix(0.35, 1.0, rays) * (0.86 - 0.17 * own),
                    height: mix(0.10, 0.24, rays),
                }
            })
        })
        .collect();
    let mut picture = mountains.to_vec();
    picture
        .par_chunks_mut(WIDTH)
        .enumerate()
        .for_each(|(row, pixels)| {
            let y = 1.0 - (row as f32 + 0.5) / HEIGHT as f32;
            for (pixel, curtains) in pixels.iter_mut().zip(&curtains) {
                let [red, green, sky] = *pixel;
                let rock = [red * 0.7, green, green * 1.04];
                if sky == 0.0 {
                    *pixel = rock;
                    continue;
                }
                let mut color = [
                    mix(0.030, 0.010, y),
                    mix(0.055, 0.018, y),
                    mix(0.105, 0.055, y),
                ];
                for curtain in curtains {
                    let up = y - curtain.base;
                    let light = if up > 0.0 {
                        (-up / curtain.height).exp()
                    } else {
                        (up / 0.018).exp()
                    };
                    let light = light * curtain.strength;
                    let high = step(0.05, 0.32, up);
                    let hue = [
                        mix(0.10, 0.52, high),
                        mix(0.95, 0.24, high),
                        mix(0.46, 0.80, high),
                    ];
                    for (value, hue) in color.iter_mut().zip(hue) {
                        *value += hue * light;
                    }
                }
                *pixel = std::array::from_fn(|index| rock[index] + color[index] * sky);
            }
        });
    let stars: Vec<_> = (0..260)
        .map(|index| {
            let of = |what| chance(index, what, 29);
            let turns = 2.0 + (of(0) * 6.0).floor();
            let twinkle = 0.75 + 0.25 * (TAU * (part * turns + of(1))).sin();
            let light = twinkle * mix(0.15, 0.75, of(2).powi(3));
            Glow {
                x: WIDTH as f32 * of(3),
                y: HEIGHT as f32 * 0.66 * of(4),
                size: (1.25, 1.25),
                color: [light * 0.92, light * 0.96, light],
                soft: 0.9,
                slant: 0.0,
            }
        })
        .collect();
    shine(&mut picture, &stars);
    picture
}

/// What stands still in a scene.
fn still(scene: Scene) -> Vec<Color> {
    match scene {
        Scene::Fire => Vec::new(),
        Scene::Rain => street(),
        Scene::Snow => forest(),
        Scene::Aurora => mountains(),
    }
}

/// One picture as RGB bytes.
fn draw(scene: Scene, still: &[Color], frame: usize) -> Vec<u8> {
    let part = frame as f32 / (SECONDS * RATE) as f32;
    let picture = match scene {
        Scene::Fire => fire(part),
        Scene::Rain => rain(still.to_vec(), part),
        Scene::Snow => snow(still.to_vec(), part),
        Scene::Aurora => aurora(still, part),
    };
    let mut bytes = vec![0; picture.len() * 3];
    bytes
        .par_chunks_mut(WIDTH * 3)
        .zip(picture.par_chunks(WIDTH))
        .enumerate()
        .for_each(|(row, (bytes, pixels))| {
            let bytes = bytes.as_chunks_mut::<3>().0.iter_mut();
            for (column, (bytes, pixel)) in bytes.zip(pixels).enumerate() {
                // Without this, dark skies show steps.
                let grain = chance(column as i32, row as i32, 5) - 0.5;
                for (byte, value) in bytes.iter_mut().zip(pixel) {
                    *byte = (value.clamp(0.0, 1.0) * 255.0 + 0.5 + grain) as u8;
                }
            }
        });
    bytes
}

/// The sound: a filter for noise.
fn sound(scene: Scene) -> Option<&'static str> {
    match scene {
        Scene::Fire => Some(
            "anoisesrc=color=brown:amplitude=0.5:seed=3,lowpass=f=420,tremolo=f=0.5:d=0.4,volume=0.8",
        ),
        Scene::Rain => Some(
            "anoisesrc=color=pink:amplitude=0.4:seed=5,highpass=f=500,lowpass=f=7500,volume=0.45",
        ),
        Scene::Snow | Scene::Aurora => None,
    }
}

/// The video of a scene. Makes it when it is not there yet.
fn video(tools: &Tools, scene: Scene) -> Result<PathBuf> {
    let name = SCENES.iter().find(|(other, _, _)| *other == scene);
    let name = name.context("unknown background")?.1;
    let folder = cache_dir().join("backgrounds");
    let path = folder.join(format!("{name}-{VERSION}.mp4"));
    if path.is_file() {
        return Ok(path);
    }
    crate::download::make_folder(&folder)
        .with_context(|| format!("could not make the folder {}", folder.display()))?;
    details::step("Drawing the background");
    eprintln!("Drawing the background \"{name}\", only this first time...");
    // Another job may do the same; the last one stays.
    let temp = tempfile::Builder::new()
        .prefix(name)
        .tempdir_in(&folder)
        .context("could not make a folder for the background")?;
    let new = temp.path().join("background.mp4");
    let mut cmd = tools.command();
    cmd.args(["-y", "-f", "rawvideo", "-pix_fmt", "rgb24"])
        .args(["-s", &format!("{WIDTH}x{HEIGHT}")])
        .args(["-r", &RATE.to_string(), "-i", "pipe:0"]);
    if let Some(sound) = sound(scene) {
        cmd.args(["-f", "lavfi", "-t", &SECONDS.to_string(), "-i", sound])
            .args(["-c:a", "aac", "-b:a", "128k"]);
    }
    cmd.args([
        "-vf",
        &format!(
            "scale={}:{}:flags=bicubic:out_color_matrix=bt709,format=yuv420p",
            SIZE.0, SIZE.1
        ),
    ])
    .args(["-colorspace", "bt709", "-color_primaries", "bt709"])
    .args(["-color_trc", "bt709", "-g", &(2 * RATE).to_string()]);
    if tools.has_encoder("libx264") {
        cmd.args(["-c:v", "libx264", "-preset", "veryfast", "-crf", "18"]);
    } else {
        cmd.args(["-c:v", "libvpx-vp9", "-crf", "20", "-b:v", "0"])
            .args(["-deadline", "realtime", "-cpu-used", "6", "-row-mt", "1"]);
    }
    cmd.args(["-movflags", "+faststart"])
        .arg(local_path(&new))
        .stdin(Stdio::piped())
        .stdout(Stdio::null());
    let mut process = tools.spawn(cmd)?;
    let mut pipe = process.child.stdin.take().context("missing FFmpeg stdin")?;
    let still = still(scene);
    for frame in 0..SECONDS * RATE {
        worker::check()?;
        if pipe.write_all(&draw(scene, &still, frame)).is_err() {
            // The end of FFmpeg says what is wrong.
            break;
        }
    }
    drop(pipe);
    process.finish()?;
    ensure!(new.is_file(), "the background was not made");
    fs::rename(&new, &path).context("could not keep the background")?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The average difference between two pictures.
    fn difference(a: &[u8], b: &[u8]) -> f64 {
        let sum: u64 = a
            .iter()
            .zip(b)
            .map(|(a, b)| u64::from(a.abs_diff(*b)))
            .sum();
        sum as f64 / a.len() as f64
    }

    #[test]
    fn the_end_of_every_scene_fits_its_start() {
        let last = SECONDS * RATE;
        for (scene, name, _) in SCENES {
            let still = still(scene);
            let draw = |frame| draw(scene, &still, frame);
            let first = draw(0);
            let normal = difference(&first, &draw(1));
            let seam = difference(&draw(last - 1), &first);
            assert!(normal > 0.0, "{name} stands still");
            assert!(seam < 1.5 * normal + 0.1, "{name}: {seam} after {normal}");
        }
    }

    #[test]
    fn a_file_goes_before_a_scene_with_its_name() {
        assert_eq!(named(Path::new("fire")), Some(Scene::Fire));
        assert_eq!(named(Path::new("fire.mp4")), None);
        assert_eq!(named(Path::new("src")), None);
    }

    #[test]
    #[ignore = "writes pictures to look at"]
    fn pictures() {
        let folder = PathBuf::from(std::env::var("SCENES").unwrap());
        for (scene, name, _) in SCENES {
            for frame in [0, 100] {
                let mut file = format!("P6 {WIDTH} {HEIGHT} 255\n").into_bytes();
                file.extend(draw(scene, &still(scene), frame));
                fs::write(folder.join(format!("{name}{frame}.ppm")), file).unwrap();
            }
        }
    }
}
