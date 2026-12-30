// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit blur; docs/PICTURE.md section 7.
//
// Test names are `<suite>_<name>` in snake case; `float_eq` compares within four units in the last place.
// The free functions' default arguments are explicit (`precision` 1, `distortion` 1, `preserve_world_position` true, `speed` 1).
// The materials whose constructors take the Vulkan backend (water, fluid jar) are not constructed here.

use hyperwm_compositor::render::blur::provider::BlurType;
use hyperwm_compositor::render::context::RenderContext;
use hyperwm_compositor::render::shader_loader::FragShader;
use hyperwm_compositor::render::vk::blur::acrylic::{AcrylicBlurMaterial, acrylic_damage_radius};
use hyperwm_compositor::render::vk::blur::aurora::AuroraBlurMaterial;
use hyperwm_compositor::render::vk::blur::fluid_jar::{
    FluidJarOutputTransform, fluid_jar_damage_radius, fluid_jar_geometry_transform,
    fluid_jar_initial_particle_count, fluid_jar_output_transform, fluid_jar_particle_capacity,
    fluid_jar_resized_particle_count, fluid_jar_simulation_size, fluid_jar_wall_velocities,
};
use hyperwm_compositor::render::vk::blur::glass::{GlassBlurMaterial, glass_damage_radius};
use hyperwm_compositor::render::vk::blur::haze::HazeBlurMaterial;
use hyperwm_compositor::render::vk::blur::heat_shimmer::HeatShimmerBlurMaterial;
use hyperwm_compositor::render::vk::blur::kawase::dual_kawase_damage_radius;
use hyperwm_compositor::render::vk::blur::material::{DefaultBlurMaterial, IVkBlurMaterial};
use hyperwm_compositor::render::vk::blur::prism::PrismBlurMaterial;
use hyperwm_compositor::render::vk::blur::ripple::{ripple_damage_radius, ripple_output_reach};
use hyperwm_compositor::render::vk::blur::water::water_damage_radius;
use hyperwm_utils::math::{CBox, Transform, Vector2D};

/// Float equality: equal within four units in the last place.
fn float_eq(a: f32, b: f32) -> bool {
    if a == b {
        return true;
    }
    let to_ordered = |v: f32| {
        let bits = v.to_bits() as i32;
        if bits < 0 { i32::MIN - bits } else { bits }
    };
    (to_ordered(a) as i64 - to_ordered(b) as i64).unsigned_abs() <= 4
}

fn v(x: f64, y: f64) -> Vector2D {
    Vector2D::new(x, y)
}

fn b(x: f64, y: f64, w: f64, h: f64) -> CBox {
    CBox::new(x, y, w, h)
}

fn transform(i: u32) -> Transform {
    Transform::from_u32(i).expect("a transform")
}

#[test]
fn blur_material_default_uses_plain_finish() {
    let ctx = RenderContext::new();
    let material = DefaultBlurMaterial;
    let requirements = material.requirements();

    assert_eq!(material.type_(), BlurType::DualKawase);
    assert_eq!(requirements.finish_fragment, FragShader::BlurFinish);
    assert!(!requirements.prepared_input);
    assert!(!requirements.live_blur);
    assert!(!material.is_animated(&ctx));
    assert_eq!(material.blur_size_for_damage(100), 40);
    assert!(float_eq(material.sample_radius(), 0.0));
}

#[test]
fn blur_material_glass_capabilities_are_configured_by_material() {
    let frost = GlassBlurMaterial::new(BlurType::Frost, FragShader::FrostFinish, false);
    let frost_requirements = frost.requirements();
    assert_eq!(frost.type_(), BlurType::Frost);
    assert_eq!(frost_requirements.finish_fragment, FragShader::FrostFinish);
    assert!(!frost_requirements.prepared_input);

    let prism = PrismBlurMaterial::new();
    let prism_requirements = prism.requirements();
    assert_eq!(prism.type_(), BlurType::Prism);
    assert_eq!(prism_requirements.finish_fragment, FragShader::PrismFinish);
    assert!(prism_requirements.prepared_input);
}

#[test]
fn blur_material_heat_shimmer_uses_animated_glass_finish() {
    let heat_shimmer = HeatShimmerBlurMaterial::new();
    let requirements = heat_shimmer.requirements();

    assert_eq!(heat_shimmer.type_(), BlurType::HeatShimmer);
    assert_eq!(requirements.finish_fragment, FragShader::HeatShimmerFinish);
    assert!(!requirements.prepared_input);
    assert!(!requirements.live_blur);
}

#[test]
fn blur_material_aurora_uses_animated_glass_finish() {
    let aurora = AuroraBlurMaterial::new();
    let requirements = aurora.requirements();

    assert_eq!(aurora.type_(), BlurType::Aurora);
    assert_eq!(requirements.finish_fragment, FragShader::AuroraFinish);
    assert!(!requirements.prepared_input);
    assert!(!requirements.live_blur);
}

#[test]
fn blur_material_haze_uses_static_pearlescent_finish() {
    let ctx = RenderContext::new();
    let haze = HazeBlurMaterial;
    let requirements = haze.requirements();

    assert_eq!(haze.type_(), BlurType::Haze);
    assert_eq!(requirements.finish_fragment, FragShader::HazeFinish);
    assert!(!requirements.prepared_input);
    assert!(!requirements.live_blur);
    assert!(!haze.is_animated(&ctx));
    assert_eq!(haze.blur_size_for_damage(100), 40);
    assert!(float_eq(haze.sample_radius(), 0.0));
}

#[test]
fn blur_material_acrylic_uses_prepared_live_finish() {
    let ctx = RenderContext::new();
    let acrylic = AcrylicBlurMaterial;
    let requirements = acrylic.requirements();

    assert_eq!(acrylic.type_(), BlurType::Acrylic);
    assert_eq!(requirements.finish_fragment, FragShader::AcrylicFinish);
    assert!(requirements.prepared_input);
    assert!(requirements.live_blur);
    assert!(!acrylic.is_animated(&ctx));
}

#[test]
fn blur_damage_dual_kawase_uses_operational_minimums() {
    assert!(float_eq(dual_kawase_damage_radius(0, 0), 2.0));
    assert!(float_eq(dual_kawase_damage_radius(-10, -10), 2.0));
}

#[test]
fn blur_damage_dual_kawase_calculates_configured_radius() {
    assert!(float_eq(dual_kawase_damage_radius(8, 1), 16.0));
    assert!(float_eq(dual_kawase_damage_radius(8, 2), 48.0));
    assert!(float_eq(dual_kawase_damage_radius(12, 3), 168.0));
}

#[test]
fn blur_damage_dual_kawase_uses_operational_maximums() {
    assert!(float_eq(dual_kawase_damage_radius(40, 8), 20400.0));
    assert!(float_eq(dual_kawase_damage_radius(100, 10), 51000.0));
}

#[test]
fn blur_damage_glass_includes_refraction_reach() {
    assert!(float_eq(glass_damage_radius(8, 1, 3.0), 19.0));
    assert!(float_eq(glass_damage_radius(12, 3, 4.25), 173.0));
}

#[test]
fn blur_damage_glass_clamps_refraction_reach() {
    assert!(float_eq(glass_damage_radius(8, 1, -1.0), 16.0));
    assert!(float_eq(glass_damage_radius(8, 1, 100.0), 36.0));
}

#[test]
fn blur_damage_acrylic_includes_filtered_refraction_reach() {
    assert!(float_eq(acrylic_damage_radius(8, 1, 3.0), 20.0));
    assert!(float_eq(acrylic_damage_radius(12, 3, 4.25), 174.0));
}

#[test]
fn blur_damage_acrylic_clamps_refraction_reach() {
    assert!(float_eq(acrylic_damage_radius(8, 1, -1.0), 16.0));
    assert!(float_eq(acrylic_damage_radius(8, 1, 100.0), 65.0));
}

#[test]
fn blur_damage_ripple_includes_bounded_displacement() {
    assert!(float_eq(ripple_damage_radius(8, 1, 6.0), 22.0));
    assert!(float_eq(ripple_damage_radius(8, 1, -1.0), 16.0));
    assert!(float_eq(ripple_damage_radius(8, 1, 100.0), 48.0));
}

#[test]
fn blur_damage_ripple_output_reach_includes_wave_width() {
    assert!(float_eq(ripple_output_reach(180.0, 24.0), 204.0));
    assert!(float_eq(ripple_output_reach(10.25, 2.25), 13.0));
    assert!(float_eq(ripple_output_reach(-1.0, -1.0), 0.0));
}

#[test]
fn blur_damage_water_includes_bounded_displacement() {
    assert!(float_eq(water_damage_radius(8, 1, 6.0), 22.0));
    assert!(float_eq(water_damage_radius(8, 1, -1.0), 16.0));
    assert!(float_eq(water_damage_radius(8, 1, 100.0), 48.0));
}

#[test]
fn fluid_jar_simulation_size_preserves_aspect_and_bounds_particles() {
    let wide = fluid_jar_simulation_size(&v(1920.0, 1080.0), 1.0);
    assert_eq!(wide, v(256.0, 144.0));
    assert!(fluid_jar_particle_capacity(&wide) <= 2048);

    let square = fluid_jar_simulation_size(&v(1000.0, 1000.0), 1.0);
    assert_eq!(square, v(250.0, 250.0));
    assert!(fluid_jar_particle_capacity(&square) <= 2048);
}

#[test]
fn fluid_jar_damage_includes_bounded_refraction() {
    assert!(float_eq(fluid_jar_damage_radius(8, 1, 1.0), 24.0));
    assert!(float_eq(fluid_jar_damage_radius(8, 2, 1.0), 56.0));
    assert!(float_eq(fluid_jar_damage_radius(8, 1, 0.0), 16.0));
    assert!(float_eq(fluid_jar_damage_radius(8, 1, 2.0), 32.0));
    assert!(float_eq(fluid_jar_damage_radius(8, 1, 4.0), 48.0));
    assert!(float_eq(fluid_jar_damage_radius(8, 1, 10.0), 96.0));
}

#[test]
fn fluid_jar_output_transforms_map_framebuffer_to_logical_coordinates() {
    let t = |xa: (f64, f64), ya: (f64, f64), o: (f64, f64)| FluidJarOutputTransform {
        x_axis: v(xa.0, xa.1),
        y_axis: v(ya.0, ya.1),
        offset: v(o.0, o.1),
    };
    let expected = [
        t((1.0, 0.0), (0.0, 1.0), (0.0, 0.0)),
        t((0.0, -1.0), (1.0, 0.0), (0.0, 1.0)),
        t((-1.0, 0.0), (0.0, -1.0), (1.0, 1.0)),
        t((0.0, 1.0), (-1.0, 0.0), (1.0, 0.0)),
        t((-1.0, 0.0), (0.0, 1.0), (1.0, 0.0)),
        t((0.0, 1.0), (1.0, 0.0), (0.0, 0.0)),
        t((1.0, 0.0), (0.0, -1.0), (0.0, 1.0)),
        t((0.0, -1.0), (-1.0, 0.0), (1.0, 1.0)),
    ];

    for (i, e) in expected.iter().enumerate() {
        let transform = fluid_jar_output_transform(transform(i as u32));
        assert_eq!(transform.x_axis, e.x_axis, "transform {i}");
        assert_eq!(transform.y_axis, e.y_axis, "transform {i}");
        assert_eq!(transform.offset, e.offset, "transform {i}");
    }
}

#[test]
fn fluid_jar_output_transforms_keep_the_floor_at_logical_bottom() {
    let output_bottom_centers = [
        v(0.5, 1.0),
        v(0.0, 0.5),
        v(0.5, 0.0),
        v(1.0, 0.5),
        v(0.5, 1.0),
        v(1.0, 0.5),
        v(0.5, 0.0),
        v(0.0, 0.5),
    ];

    for (i, point) in output_bottom_centers.iter().enumerate() {
        let transform = fluid_jar_output_transform(transform(i as u32));
        let logical = transform.x_axis * point.x + transform.y_axis * point.y + transform.offset;
        assert_eq!(logical, v(0.5, 1.0), "transform {i}");
    }
}

#[test]
fn fluid_jar_output_transform_vectors_round_trip() {
    let logical_vector = v(0.25, -0.75);

    for i in 0..8 {
        let transform = fluid_jar_output_transform(transform(i));
        let output_vector = v(
            transform.x_axis.x * logical_vector.x + transform.x_axis.y * logical_vector.y,
            transform.y_axis.x * logical_vector.x + transform.y_axis.y * logical_vector.y,
        );
        let round_trip = transform.x_axis * output_vector.x + transform.y_axis * output_vector.y;
        assert_eq!(round_trip, logical_vector, "transform {i}");
    }
}

#[test]
fn fluid_jar_simulation_size_rejects_empty_extents() {
    assert_eq!(
        fluid_jar_simulation_size(&v(0.0, 100.0), 1.0),
        Vector2D::default()
    );
    assert_eq!(
        fluid_jar_simulation_size(&v(100.0, 0.0), 1.0),
        Vector2D::default()
    );
}

#[test]
fn fluid_jar_precision_scales_simulation_and_clamps() {
    assert_eq!(
        fluid_jar_simulation_size(&v(1920.0, 1080.0), 0.5),
        v(128.0, 72.0)
    );
    assert_eq!(
        fluid_jar_simulation_size(&v(1920.0, 1080.0), 2.0),
        v(512.0, 288.0)
    );
    assert_eq!(
        fluid_jar_simulation_size(&v(1920.0, 1080.0), 4.0),
        v(1024.0, 576.0)
    );
    assert_eq!(
        fluid_jar_simulation_size(&v(1920.0, 1080.0), 8.0),
        v(2048.0, 1152.0)
    );
    assert_eq!(
        fluid_jar_simulation_size(&v(1920.0, 1080.0), 0.1),
        v(128.0, 72.0)
    );
    assert_eq!(
        fluid_jar_simulation_size(&v(1920.0, 1080.0), 20.0),
        v(2048.0, 1152.0)
    );
}

#[test]
fn fluid_jar_maximum_precision_bounds_particle_capacity() {
    let size = fluid_jar_simulation_size(&v(4096.0, 4096.0), 8.0);
    assert_eq!(size, v(2048.0, 2048.0));
    assert_eq!(fluid_jar_particle_capacity(&size), 131072);
}

#[test]
fn fluid_jar_fill_amount_controls_initial_particles() {
    let size = v(256.0, 144.0);
    assert_eq!(fluid_jar_particle_capacity(&size), 1152);
    assert_eq!(fluid_jar_initial_particle_count(&size, 0.4), 460);
    assert_eq!(fluid_jar_initial_particle_count(&size, -1.0), 0);
    assert_eq!(fluid_jar_initial_particle_count(&size, 2.0), 1152);
}

#[test]
fn fluid_jar_resize_preserves_particles() {
    assert_eq!(fluid_jar_resized_particle_count(460, &v(256.0, 144.0)), 460);
    assert_eq!(fluid_jar_resized_particle_count(460, &v(64.0, 64.0)), 460);
    assert_eq!(fluid_jar_resized_particle_count(64, &v(256.0, 144.0)), 64);
}

#[test]
fn fluid_jar_geometry_transform_preserves_world_position_during_move() {
    let transform = fluid_jar_geometry_transform(
        &b(100.0, 200.0, 800.0, 600.0),
        &b(140.0, 220.0, 800.0, 600.0),
        &v(200.0, 150.0),
        &v(200.0, 150.0),
        true,
    );
    assert_eq!(transform.position_scale, v(1.0, 1.0));
    assert_eq!(transform.position_offset, v(-10.0, 5.0));
    assert_eq!(transform.velocity_scale, v(1.0, 1.0));
}

#[test]
fn fluid_jar_geometry_transform_preserves_stationary_resize_edges() {
    let right = fluid_jar_geometry_transform(
        &b(0.0, 0.0, 800.0, 600.0),
        &b(0.0, 0.0, 1000.0, 600.0),
        &v(200.0, 150.0),
        &v(250.0, 150.0),
        true,
    );
    assert_eq!(right.position_scale, v(1.0, 1.0));
    assert_eq!(right.position_offset, v(0.0, 0.0));

    let left = fluid_jar_geometry_transform(
        &b(0.0, 0.0, 800.0, 600.0),
        &b(-200.0, 0.0, 1000.0, 600.0),
        &v(200.0, 150.0),
        &v(250.0, 150.0),
        true,
    );
    assert_eq!(left.position_scale, v(1.0, 1.0));
    assert_eq!(left.position_offset, v(50.0, 0.0));

    let bottom = fluid_jar_geometry_transform(
        &b(0.0, 0.0, 800.0, 600.0),
        &b(0.0, 0.0, 800.0, 800.0),
        &v(200.0, 150.0),
        &v(200.0, 200.0),
        true,
    );
    assert_eq!(bottom.position_scale, v(1.0, 1.0));
    assert_eq!(bottom.position_offset, v(0.0, 50.0));
}

#[test]
fn fluid_jar_discontinuous_geometry_follows_container() {
    let transform = fluid_jar_geometry_transform(
        &b(0.0, 0.0, 800.0, 600.0),
        &b(1200.0, 400.0, 1000.0, 800.0),
        &v(200.0, 150.0),
        &v(250.0, 200.0),
        false,
    );
    assert_eq!(transform.position_scale, v(1.25, 4.0 / 3.0));
    assert_eq!(transform.position_offset, v(0.0, 0.0));
    assert_eq!(transform.velocity_scale, v(0.0, 0.0));
}

#[test]
fn fluid_jar_wall_velocity_uses_simulation_coordinates() {
    let moved = fluid_jar_wall_velocities(
        &b(0.0, 0.0, 800.0, 600.0),
        &b(6.0, 6.0, 800.0, 600.0),
        &v(200.0, 150.0),
        1.0 / 60.0,
        1.0,
    );
    assert!(float_eq(moved[0], 0.5));
    assert!(float_eq(moved[1], 0.5));
    assert!(float_eq(moved[2], -0.5));

    let faster_simulation = fluid_jar_wall_velocities(
        &b(0.0, 0.0, 800.0, 600.0),
        &b(6.0, 6.0, 800.0, 600.0),
        &v(200.0, 150.0),
        1.0 / 60.0,
        2.0,
    );
    assert!(float_eq(faster_simulation[0], 0.25));
    assert!(float_eq(faster_simulation[1], 0.25));
    assert!(float_eq(faster_simulation[2], -0.25));

    let resized = fluid_jar_wall_velocities(
        &b(0.0, 0.0, 800.0, 600.0),
        &b(0.0, 0.0, 806.0, 600.0),
        &v(200.0, 150.0),
        1.0 / 60.0,
        1.0,
    );
    assert!(float_eq(resized[0], 0.0));
    assert!((resized[1] - 6.0 * (200.0 / 806.0) / 3.0).abs() <= 0.0001);
    assert!(float_eq(resized[2], 0.0));
}

#[test]
fn fluid_jar_wall_velocity_rejects_invalid_intervals_and_clamps_spikes() {
    assert_eq!(
        fluid_jar_wall_velocities(
            &b(0.0, 0.0, 800.0, 600.0),
            &b(10.0, 0.0, 800.0, 600.0),
            &v(200.0, 150.0),
            0.0,
            1.0
        ),
        [0.0f32; 4]
    );

    let velocity = fluid_jar_wall_velocities(
        &b(0.0, 0.0, 800.0, 600.0),
        &b(1000.0, 0.0, 800.0, 600.0),
        &v(200.0, 150.0),
        1.0 / 60.0,
        1.0,
    );
    assert!(float_eq(velocity[0], 1.25));
    assert!(float_eq(velocity[1], 1.25));

    assert_eq!(
        fluid_jar_wall_velocities(
            &b(0.0, 0.0, 800.0, 600.0),
            &b(10.0, 0.0, 800.0, 600.0),
            &v(200.0, 150.0),
            1.0 / 60.0,
            0.0
        ),
        [0.0f32; 4]
    );
}
