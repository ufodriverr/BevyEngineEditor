// Day and night (rules.ron: start_hour 8, night 19..5). The kit runs 30 game minutes per real minute;
// `minutes_per_second` speeds that up for the slice. Moves the Sun, dims it, and blends the sky (Environment
// clear colour + ambient) and the camera fog between day, dusk and night. Shows the clock on the HUD.

fn start() {
    this.minutes = param("start_hour", 8.0) * 60.0;
    this.rate = param("minutes_per_second", 6.0);
    this.t = 0.0;
}

fn mix3(a, b, t) {
    a + (b - a) * clamp(t, 0.0, 1.0)
}

fn color(v) {
    #{ Srgba: #{ red: v.x, green: v.y, blue: v.z, alpha: 1.0 } }
}

fn update(dt) {
    this.minutes += this.rate * dt;
    if key_just_pressed("N") { this.minutes += 180.0; }   // skip 3 hours (test key)
    let hour = (this.minutes / 60.0) % 24.0;
    let day = (this.minutes / 1440.0).floor().to_int() + 1;

    // Sun height: 0 at 6:00 and 18:00, highest at 12:00.
    let h = sin((hour - 6.0) / 12.0 * 3.14159);
    let sun = find("Sun");
    let pitch = -max(h, 0.08) * 75.0;
    let yaw = 35.0 + (hour - 12.0) * 12.0;

    // 1 = full day, 0 = night (smooth over dawn and dusk).
    let daylight = clamp(h * 4.0 + 0.3, 0.0, 1.0);
    let dusk = clamp(1.0 - abs(h) * 5.0, 0.0, 1.0);

    let sky_day = vec3(0.47, 0.72, 0.93);
    let sky_dusk = vec3(0.93, 0.6, 0.42);
    let sky_night = vec3(0.04, 0.06, 0.14);
    let sky = this.mix3(this.mix3(sky_night, sky_day, daylight), sky_dusk, dusk * 0.7);

    this.t -= dt;
    if this.t <= 0.0 {
        this.t = 0.1;
        if sun != () {
            sun.rotation = vec3(pitch, yaw, 0.0);
            let warm = this.mix3(vec3(1.0, 0.95, 0.85), vec3(1.0, 0.6, 0.35), dusk);
            sun.set("DirectionalLight", #{
                illuminance: 300.0 + 8700.0 * daylight,
                color: #{ LinearRgba: #{ red: warm.x, green: warm.y, blue: warm.z, alpha: 1.0 } }
            });
        }
        let env = find("Environment");
        if env != () {
            env.set("Environment", #{ clear_color: this.color(sky), ambient_brightness: 120.0 + 330.0 * daylight });
        }
        let cam = find("Main Camera");
        if cam != () {
            let fog = this.mix3(sky, vec3(0.8, 0.85, 0.9), 0.25 * daylight);
            cam.set("CameraEffects", #{ fog_color: this.color(fog) });
        }
        let hh = hour.floor().to_int();
        let mm = ((hour - hour.floor()) * 60.0).floor().to_int();
        let pad = if mm < 10 { "0" } else { "" };
        let night = if daylight < 0.3 { "  (night)" } else { "" };
        set_text("HudClock", `Day ${day}  ${hh}:${pad}${mm}${night}`);
    }
}
