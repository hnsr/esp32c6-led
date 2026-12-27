#![no_std]
#![no_main]
#![deny(
    clippy::mem_forget,
    reason = "mem::forget is generally not safe to do with esp_hal types, especially those \
    holding buffers for the duration of a data transfer."
)]
#![deny(clippy::large_stack_frames)]

use embassy_executor::Spawner;
use embassy_time::{Duration, Ticker};
use esp_hal::clock::CpuClock;
use esp_hal::delay::Delay;
use esp_hal::gpio;
use esp_hal::interrupt::software::SoftwareInterruptControl;
use esp_hal::rng::Rng;
use esp_hal::time::Instant;
use esp_hal::timer::timg::TimerGroup;
use esp_println::println;
use esp32c6_led::button::{BUTTON_EVENTS, ButtonEvent, button_task};
use esp32c6_led::driver::AddressableLedRmtDriver;
use esp32c6_led::effect::{Effect, Flickering, Matrix, PulsatingColor, RandomColor, StaticColor};
use esp32c6_led::hw::{DiodeLayout, HardwareConfig, HardwareKind, LedChip, TemperatureRange};
use esp32c6_led::layout::Linear;
use esp32c6_led::render::{RenderContext, render};
use esp32c6_led::zigbee::lamp::LampCapabilities;
use esp32c6_led::zigbee::request_network_reset;
use esp32c6_led::zigbee::start_zigbee;

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    println!("PANIC: {info}");
    let delay = Delay::new();
    loop {
        delay.delay_millis(10000);
    }
}

// This creates a default app-descriptor required by the esp-idf bootloader.
// For more information see: <https://docs.espressif.com/projects/esp-idf/en/stable/esp32/api-reference/system/app_image_format.html#application-description>
esp_bootloader_esp_idf::esp_app_desc!();

#[esp_rtos::main]
async fn main(spawner: Spawner) -> ! {
    let config = esp_hal::Config::default().with_cpu_clock(CpuClock::max());
    let peripherals = esp_hal::init(config);

    // Setup timer and interrupts, and start the scheduler
    let software_interrupts = SoftwareInterruptControl::new(peripherals.SW_INTERRUPT);
    let timers = TimerGroup::new(peripherals.TIMG0);
    esp_rtos::start(timers.timer0, software_interrupts.software_interrupt0);

    // Setup effect switch / zigbee reset button using internal pull-up on GPIO3
    let button = gpio::Input::new(
        peripherals.GPIO14,
        gpio::InputConfig::default().with_pull(gpio::Pull::Up),
    );
    spawner.spawn(button_task(button).unwrap());

    // Routes log messages from libraries to the serial output.
    esp_println::logger::init_logger_from_env();

    // Reserve 64 KiB of RAM and register it with the global allocator.
    // fixme: should dump heap stats with esp_alloc::HEAP.stats() (afrer driver construction and
    //        zigbee init).
    // fixme: this should probably also follow hardware config?
    esp_alloc::heap_allocator!(size: 64 * 1024);

    let rng = Rng::new();

    println!("Instantiating layout, effects and driver");

    let mut layout = Linear {};
    let mut effect_pulsating = PulsatingColor {};
    let mut effect_random = RandomColor {};
    let mut effect_static = StaticColor {};
    let mut effect_matrix = Matrix::new();
    let mut effect_flickering = Flickering::new();

    let effects: [&mut dyn Effect; 5] = [
        &mut effect_pulsating,
        &mut effect_matrix,
        &mut effect_flickering,
        &mut effect_random,
        &mut effect_static,
    ];

    let mut active_effect: usize = 0;

    let config = HardwareConfig {
        kind: HardwareKind::AddressableStrip {
            chip: LedChip::Sk6812,
        },
        diodes: DiodeLayout::Rgbw {
            physical_temperature_mireds: 370, // ~2700K
            emulated_temperature_mireds: Some(TemperatureRange {
                min_mireds: 154, // ~6500K
                max_mireds: 455, // ~2200K
            }),
        },
        led_count: 40,
    };

    // fixme: pick driver based on config
    // fixme: make GPIO8 variable depending on LED HW config
    let mut driver = AddressableLedRmtDriver::new(&config, peripherals.RMT, peripherals.GPIO8);
    let mut ctx = RenderContext::new(&rng, config.led_count);

    let lamp_capabilities = LampCapabilities::from_hardware(&config);

    println!("Starting Zigbee");
    let lamp_state = start_zigbee(
        spawner,
        peripherals.IEEE802154,
        peripherals.FLASH,
        lamp_capabilities,
    )
    .await;

    println!("Starting rendering loop");

    // Set up a ticker for 40 hz
    let mut ticker = Ticker::every(Duration::from_millis(25));

    // Uncomment this and the other timing lines to measure render loop performance
    // let mut timing = LoopTimings::<400>::new("renderer");

    loop {
        // Check button events
        while let Ok(event) = BUTTON_EVENTS.try_receive() {
            match event {
                ButtonEvent::ShortPress => {
                    active_effect = (active_effect + 1) % effects.len();
                    println!("Switching to effect {}", active_effect);
                }
                ButtonEvent::LongPress => {
                    println!("Resetting Zigbee network state");
                    request_network_reset();
                }
            }
        }
        // timing.begin();

        // fixme: using f32 might not be stable for long uptimes
        ctx.time_s = Instant::now().duration_since_epoch().as_micros() as f32 / 1_000_000.0;

        render(
            &mut ctx,
            &mut layout,
            effects[active_effect],
            &mut driver,
            Some(lamp_state),
        );

        // timing.end_work();
        // if timing.report_if_ready() {
        //     ticker.reset();
        // }

        // Suspend render loop until next tick, allowing zigbee task to run
        ticker.next().await;

        // fixme: detect when rendering takes too long, it needs to allow zigbee task to handle
        //   requests in a reasonable time and before the mac receive queue fills (mac
        //   frame acknowledgements are handled through interruption)
    }
}
