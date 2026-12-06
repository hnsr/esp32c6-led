use crate::color::Rgb;
use crate::layout::Coord;
use crate::math::random_unit;
use crate::render::RenderContext;

pub struct TemperatureSample {
    /// 0.0 = coldest supported white, 1.0 = warmest
    pub temperature: f32,
    pub intensity: f32,
}

pub trait Effect {
    // fn update(ctx): updates effect state, returns true if we need to re-render
    // fn get_color(ctd, index, coord): gets color for given led
    fn get_color(
        &mut self,
        ctx: &RenderContext,
        base_color: Rgb,
        index: usize,
        coord: Coord
    ) -> Rgb;

    fn get_temperature(
        &mut self,
        ctx: &RenderContext,
        base_temperature: f32,
        index: usize,
        coord: Coord,
    ) -> TemperatureSample;

    fn get_intensity(
        &mut self,
        ctx: &RenderContext,
        index: usize,
        coord: Coord,
    ) -> f32;
}

// todo: move to separate per-effect modules

pub struct StaticColor {}

impl Effect for StaticColor {
    fn get_color(
        &mut self,
        _ctx: &RenderContext,
        base_color: Rgb,
        _index: usize,
        _coord: Coord
    ) -> Rgb {
        base_color
    }

    fn get_temperature(
        &mut self,
        _ctx: &RenderContext,
        base_temperature: f32,
        _index: usize,
        _coord: Coord
    ) -> TemperatureSample {
        TemperatureSample {
            temperature: base_temperature,
            intensity: 1.0,
        }
    }

    fn get_intensity(&mut self, _ctx: &RenderContext, _index: usize, _coord: Coord) -> f32 {
        1.0
    }
}

pub struct RandomColor {}

impl Effect for RandomColor {
    fn get_color(
        &mut self,
        ctx: &RenderContext,
        _base_color: Rgb,
        _index: usize,
        _coord: Coord
    ) -> Rgb {
        Rgb {
            red: random_unit(ctx.rng),
            green: random_unit(ctx.rng),
            blue: random_unit(ctx.rng),
        }
    }

    fn get_temperature(
        &mut self,
        ctx: &RenderContext,
        _base_temperature: f32,
        _index: usize,
        _coord: Coord
    ) -> TemperatureSample {
        TemperatureSample {
            temperature: random_unit(ctx.rng),
            intensity: random_unit(ctx.rng),
        }
    }

    fn get_intensity(&mut self, ctx: &RenderContext, _index: usize, _coord: Coord) -> f32 {
        random_unit(ctx.rng)
    }
}

pub struct PulsatingColor {}

impl Effect for PulsatingColor {
    fn get_color(
        &mut self,
        ctx: &RenderContext,
        base_color: Rgb,
        _index: usize,
        coord: Coord
    ) -> Rgb {
        let phase = ctx.time_s * core::f32::consts::TAU + coord.x;
        let wave = (libm::sinf(phase) + 1.0) * 0.5;
        Rgb {
            red: base_color.red * wave,
            green: base_color.green * wave,
            blue: base_color.blue * wave
        }
    }

    fn get_temperature(
        &mut self,
        ctx: &RenderContext,
        _base_temperature: f32,
        _index: usize,
        coord: Coord
    ) -> TemperatureSample {
        let phase = ctx.time_s * core::f32::consts::TAU + coord.x;
        let wave = (libm::sinf(phase) + 1.0) * 0.5;
        TemperatureSample {
            temperature: wave,
            intensity: 0.5 + wave / 2.0,
        }
    }

    fn get_intensity(
        &mut self,
        ctx: &RenderContext,
        _index: usize,
        coord: Coord
    ) -> f32 {
        let phase = ctx.time_s * core::f32::consts::TAU + coord.x;
        let wave = (libm::sinf(phase) + 1.0) * 0.5;
        wave
    }
}

/// Several falling streams share one column to give a strip a denser rain effect.
/// LED 0 is the top; increasing indices are the direction of travel.
pub struct Matrix {
    streams: [MatrixStream; 4],
    last_time_s: Option<f32>,
    flicker_seed: u32,
}

#[derive(Clone, Copy)]
struct MatrixStream {
    head: f32,
    speed: f32,
    trail_length: f32,
}

impl Matrix {
    pub const fn new() -> Self {
        Self {
            streams: [MatrixStream {
                head: 0.0,
                speed: 0.0,
                trail_length: 0.0,
            }; 4],
            last_time_s: None,
            flicker_seed: 0,
        }
    }

    fn random_stream(ctx: &RenderContext) -> MatrixStream {
        MatrixStream {
            head: 0.0,
            // Pixels per second, independent of the rendering frame rate.
            speed: 9.0 + random_unit(ctx.rng) * 12.0,
            trail_length: (ctx.led_count as f32 * 0.28).clamp(4.0, 16.0)
                * (0.7 + random_unit(ctx.rng) * 0.6),
        }
    }

    fn update(&mut self, ctx: &RenderContext) {
        let Some(last_time_s) = self.last_time_s else {
            self.flicker_seed = ctx.rng.random();
            for stream in &mut self.streams {
                *stream = Self::random_stream(ctx);
                // Start with rain already spread along the column.
                stream.head = random_unit(ctx.rng)
                    * (ctx.led_count as f32 + stream.trail_length);
            }
            self.last_time_s = Some(ctx.time_s);
            return;
        };

        // The renderer calls us for every LED, but streams advance once per frame.
        if last_time_s == ctx.time_s {
            return;
        }
        let elapsed = (ctx.time_s - last_time_s).max(0.0);
        self.last_time_s = Some(ctx.time_s);

        for stream in &mut self.streams {
            stream.head += stream.speed * elapsed;
            // Let the whole trail leave the strip before starting another stream.
            if stream.head >= ctx.led_count as f32 + stream.trail_length {
                *stream = Self::random_stream(ctx);
                stream.head = -random_unit(ctx.rng) * stream.trail_length * 0.7;
            }
        }
    }

    /// Return total intensity and the part of it that should be white.
    fn sample(&mut self, ctx: &RenderContext, index: usize) -> (f32, f32) {
        self.update(ctx);
        if index >= ctx.led_count {
            return (0.0, 0.0);
        }

        // Hash the LED and a 12 Hz time step: stable between frames, with occasional
        // darker "missing glyphs". No per-LED storage or heap allocation is needed.
        let tick = (ctx.time_s * 12.0) as u32;
        let mut noise = self.flicker_seed
            ^ (index as u32).wrapping_mul(0x9e37_79b9)
            ^ tick.wrapping_mul(0x85eb_ca6b);
        noise ^= noise >> 16;
        noise = noise.wrapping_mul(0x7feb_352d);
        noise ^= noise >> 15;
        let flicker = if noise & 0xf == 0 {
            0.2
        } else {
            0.65 + (noise & 0xff) as f32 * (0.35 / 255.0)
        };

        let mut intensity: f32 = 0.0;
        let mut white: f32 = 0.0;
        for stream in &self.streams {
            let distance = stream.head - index as f32;
            if distance < 0.0 || distance >= stream.trail_length {
                continue;
            }

            // The leading pixel stays bright; the trail fades quadratically and
            // flickers. White disappears quickly, revealing the lamp's full hue.
            let (brightness, whiteness) = if distance < 1.0 {
                (1.0, 0.85)
            } else {
                let fade = 1.0 - (distance - 1.0) / (stream.trail_length - 1.0);
                let brightness = 0.55 * fade * fade * flicker;
                let hot = (1.0 - (distance - 1.0) / 2.0).max(0.0);
                (brightness, brightness * 0.35 * hot * hot)
            };

            // Overlapping streams keep their brightest contribution rather than
            // adding up and washing the whole column out to white.
            intensity = intensity.max(brightness);
            white = white.max(whiteness);
        }
        (intensity, white)
    }
}

impl Default for Matrix {
    fn default() -> Self {
        Self::new()
    }
}

impl Effect for Matrix {
    fn get_color(
        &mut self,
        ctx: &RenderContext,
        base_color: Rgb,
        index: usize,
        _coord: Coord,
    ) -> Rgb {
        let (intensity, white) = self.sample(ctx, index);
        let colored = intensity - white;
        Rgb {
            red: base_color.red * colored + white,
            green: base_color.green * colored + white,
            blue: base_color.blue * colored + white,
        }
    }

    fn get_temperature(
        &mut self,
        ctx: &RenderContext,
        base_temperature: f32,
        index: usize,
        _coord: Coord,
    ) -> TemperatureSample {
        TemperatureSample {
            temperature: base_temperature,
            intensity: self.sample(ctx, index).0,
        }
    }

    fn get_intensity(&mut self, ctx: &RenderContext, index: usize, _coord: Coord) -> f32 {
        self.sample(ctx, index).0
    }
}

/// Independent fairy-light sparkles over a faint background glow.
#[derive(Default)]
pub struct Flickering {
    seed: Option<u32>,
}

struct TwinkleSample {
    intensity: f32,
    sparkle: f32,
    tint: f32,
}

impl Flickering {
    pub const fn new() -> Self {
        Self { seed: None }
    }

    // Derive repeatable random values from each LED and sparkle number. Unlike
    // drawing new random values every frame, this gives each sparkle a smooth
    // lifetime, independent of frame rate, without storing state for every LED.
    fn hash(mut value: u32) -> u32 {
        value ^= value >> 16;
        value = value.wrapping_mul(0x7feb_352d);
        value ^= value >> 15;
        value = value.wrapping_mul(0x846c_a68b);
        value ^ (value >> 16)
    }

    fn unit(value: u32) -> f32 {
        (value >> 8) as f32 * (1.0 / 16_777_216.0)
    }

    fn sample(&mut self, ctx: &RenderContext, index: usize) -> TwinkleSample {
        let seed = *self.seed.get_or_insert_with(|| ctx.rng.random());
        let pixel = Self::hash(seed ^ (index as u32).wrapping_mul(0x9e37_79b9));
        let period = 1.6 + Self::unit(pixel) * 2.8;
        let offset = Self::unit(Self::hash(pixel ^ 0xa511_e9b3));
        let phase = ctx.time_s / period + offset;
        let cycle = libm::floorf(phase);
        let age = (phase - cycle) * period;
        let event = Self::hash(pixel ^ (cycle as u32).wrapping_mul(0x85eb_ca6b));
        let duration = 0.45 + Self::unit(event) * 0.8;

        // A quick, soft rise followed by a longer fade. Smoothstep rounds both
        // ends so the strip twinkles rather than abruptly switching on and off.
        let t = (age / duration).clamp(0.0, 1.0);
        let envelope = if t < 0.18 { t / 0.18 } else { (1.0 - t) / 0.82 };
        let sparkle = envelope * envelope * (3.0 - 2.0 * envelope);
        let peak = 0.6 + Self::unit(Self::hash(event ^ 0x63d8_3595)) * 0.4;

        TwinkleSample {
            intensity: 0.02 + 0.98 * sparkle * peak,
            sparkle,
            tint: Self::unit(Self::hash(event ^ 0xb529_7a4d)),
        }
    }
}

impl Effect for Flickering {
    fn get_color(
        &mut self,
        ctx: &RenderContext,
        base_color: Rgb,
        index: usize,
        _coord: Coord,
    ) -> Rgb {
        let sample = self.sample(ctx, index);
        // Keep the lamp's hue, with randomly paler sparkle peaks for a little
        // icy glitter. Even the palest peak retains at least half the base color.
        let white = sample.sparkle * (0.15 + sample.tint * 0.35);
        Rgb {
            red: (base_color.red * (1.0 - white) + white) * sample.intensity,
            green: (base_color.green * (1.0 - white) + white) * sample.intensity,
            blue: (base_color.blue * (1.0 - white) + white) * sample.intensity,
        }
    }

    fn get_temperature(
        &mut self,
        ctx: &RenderContext,
        base_temperature: f32,
        index: usize,
        _coord: Coord,
    ) -> TemperatureSample {
        let sample = self.sample(ctx, index);
        let base = base_temperature.clamp(0.0, 1.0);
        // At the coldest setting, 15% of sparkles are warm; at the warmest,
        // 85% are warm. The middle gives an even mix, keeping both kinds visible.
        let warm_probability = 0.15 + 0.7 * base;
        let target = if sample.tint < warm_probability { 1.0 } else { 0.0 };
        TemperatureSample {
            // Move toward the sparkle's temperature as it brightens, returning
            // to the selected temperature as it fades into the background.
            temperature: base + (target - base) * sample.sparkle,
            intensity: sample.intensity,
        }
    }

    fn get_intensity(&mut self, ctx: &RenderContext, index: usize, _coord: Coord) -> f32 {
        self.sample(ctx, index).intensity
    }
}
