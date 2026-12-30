// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

use hyperwm_compositor::helpers::deformable_mesh::{DeformableMesh, MeshRenderVertex};
use hyperwm_utils::math::{CBox, Transform, Vector2D};

/// Float equality: within 4 ULPs.
fn float_eq(a: f32, b: f32) -> bool {
    a == b || (a - b).abs() <= 4.0 * f32::EPSILON * a.abs().max(b.abs())
}

fn verts(mesh: &DeformableMesh, b: CBox, out: CBox, tex: Vector2D) -> Vec<MeshRenderVertex> {
    mesh.vertices_for_box(&b, &out, &tex, 1.0, Transform::Normal, &Vector2D::default())
}

#[test]
fn helpers_deformable_mesh_set_size_clamps() {
    let mut mesh = DeformableMesh::default();

    mesh.set_size(1);
    assert_eq!(mesh.size(), 2);

    mesh.set_size(64);
    assert_eq!(mesh.size(), 32);
}

#[test]
fn helpers_deformable_mesh_noop_update_keeps_extents() {
    let mut mesh = DeformableMesh::new(4);
    let box_ = CBox::new(10.0, 20.0, 100.0, 50.0);

    mesh.on_position_update(&box_, &box_, 1.0, None);

    let extents = mesh.transformed_extents(&box_);
    assert_eq!(extents.x, box_.x);
    assert_eq!(extents.y, box_.y);
    assert_eq!(extents.w, box_.w);
    assert_eq!(extents.h, box_.h);
    assert!(mesh.stable(0.0, 0.0));
}

#[test]
fn helpers_deformable_mesh_position_update_expands_extents() {
    let mut mesh = DeformableMesh::new(4);

    let previous = CBox::new(0.0, 0.0, 100.0, 50.0);
    let current = CBox::new(10.0, 0.0, 100.0, 50.0);
    mesh.on_position_update(&previous, &current, 1.0, None);

    let extents = mesh.transformed_extents(&current);
    assert!(extents.x < current.x);
    assert!(extents.x + extents.w >= current.x + current.w);
    assert!(!mesh.stable(0.0, 0.0));
}

#[test]
fn helpers_deformable_mesh_grab_point_anchors_nearest_vertices() {
    let mut mesh = DeformableMesh::new(3);

    let previous = CBox::new(0.0, 0.0, 100.0, 100.0);
    let current = CBox::new(0.0, 0.0, 100.0, 120.0);
    mesh.on_position_update(&previous, &current, 1.0, Some(Vector2D::new(0.5, 0.0)));

    let vertices = verts(&mesh, current, current, Vector2D::new(100.0, 120.0));

    let topcenter = vertices
        .iter()
        .find(|v| v.u == 0.5 && v.v == 0.0)
        .expect("top center vertex");
    let center = vertices
        .iter()
        .find(|v| v.u == 0.5 && v.v == 0.5)
        .expect("center vertex");

    assert!((topcenter.y - topcenter.v).abs() < (center.y - center.v).abs());
}

#[test]
fn helpers_deformable_mesh_position_update_clamps_displacement() {
    let mut mesh = DeformableMesh::new(4);

    let previous = CBox::new(0.0, 0.0, 100.0, 50.0);
    let current = CBox::new(1000.0, 1000.0, 100.0, 50.0);
    mesh.on_position_update(&previous, &current, 2.0, None);

    let extents = mesh.transformed_extents(&current);
    assert!(extents.x >= current.x - 16.001);
    assert!(extents.y >= current.y - 16.001);
    assert!(extents.x + extents.w <= current.x + current.w + 16.001);
    assert!(extents.y + extents.h <= current.y + current.h + 16.001);
}

#[test]
fn helpers_deformable_mesh_vertices_for_box_builds_triangles() {
    let mesh = DeformableMesh::new(2);

    let b = CBox::new(0.0, 0.0, 100.0, 50.0);
    let vertices = verts(&mesh, b, b, Vector2D::new(100.0, 50.0));

    assert_eq!(vertices.len(), 6);
    let front = vertices.first().unwrap();
    assert!(float_eq(front.x, 0.0));
    assert!(float_eq(front.y, 0.0));
    assert!(float_eq(front.u, 0.0));
    assert!(float_eq(front.v, 0.0));

    let back = vertices.last().unwrap();
    assert!(float_eq(back.x, 1.0));
    assert!(float_eq(back.y, 1.0));
    assert!(float_eq(back.u, 1.0));
    assert!(float_eq(back.v, 1.0));
}

#[test]
fn helpers_deformable_mesh_vertices_use_texture_origin() {
    let mesh = DeformableMesh::new(2);

    let b = CBox::new(100.0, 200.0, 300.0, 400.0);
    let vertices = mesh.vertices_for_box(
        &b,
        &b,
        &Vector2D::new(300.0, 400.0),
        1.0,
        Transform::Normal,
        &Vector2D::new(100.0, 200.0),
    );

    assert_eq!(vertices.len(), 6);
    assert!(float_eq(vertices.first().unwrap().u, 0.0));
    assert!(float_eq(vertices.first().unwrap().v, 0.0));
    assert!(float_eq(vertices.last().unwrap().u, 1.0));
    assert!(float_eq(vertices.last().unwrap().v, 1.0));
}

#[test]
fn helpers_deformable_mesh_source_box_is_limited_to_input() {
    let mut mesh = DeformableMesh::new(4);

    let previous = CBox::new(0.0, 0.0, 100.0, 100.0);
    let current = CBox::new(10.0, 0.0, 100.0, 100.0);
    mesh.on_position_update(&previous, &current, 1.0, None);

    let source = mesh.source_box_for_output(&current, &CBox::new(20.0, 20.0, 20.0, 20.0));
    assert!(!source.empty());
    assert!(source.x >= current.x);
    assert!(source.y >= current.y);
    assert!(source.x + source.w <= current.x + current.w);
    assert!(source.y + source.h <= current.y + current.h);
}

#[test]
fn helpers_deformable_mesh_vertices_for_box_transforms_uvs() {
    struct TransformCase {
        transform: Transform,
        top_left: Vector2D,
        bottom_right: Vector2D,
    }

    let b = CBox::new(100.0, 200.0, 300.0, 400.0);
    let texture_size = Vector2D::new(1920.0, 1080.0);
    let v = Vector2D::new;
    let cases = [
        TransformCase {
            transform: Transform::Normal,
            top_left: v(100.0, 200.0),
            bottom_right: v(400.0, 600.0),
        },
        TransformCase {
            transform: Transform::_90,
            top_left: v(200.0, 980.0),
            bottom_right: v(600.0, 680.0),
        },
        TransformCase {
            transform: Transform::_180,
            top_left: v(1820.0, 880.0),
            bottom_right: v(1520.0, 480.0),
        },
        TransformCase {
            transform: Transform::_270,
            top_left: v(1720.0, 100.0),
            bottom_right: v(1320.0, 400.0),
        },
        TransformCase {
            transform: Transform::Flipped,
            top_left: v(1820.0, 200.0),
            bottom_right: v(1520.0, 600.0),
        },
        TransformCase {
            transform: Transform::Flipped90,
            top_left: v(200.0, 100.0),
            bottom_right: v(600.0, 400.0),
        },
        TransformCase {
            transform: Transform::Flipped180,
            top_left: v(100.0, 880.0),
            bottom_right: v(400.0, 480.0),
        },
        TransformCase {
            transform: Transform::Flipped270,
            top_left: v(1720.0, 980.0),
            bottom_right: v(1320.0, 680.0),
        },
    ];

    let mesh = DeformableMesh::new(2);
    for test in cases {
        let vertices = mesh.vertices_for_box(
            &b,
            &b,
            &texture_size,
            1.0,
            test.transform,
            &Vector2D::default(),
        );

        assert_eq!(vertices.len(), 6, "{:?}", test.transform);
        let front = vertices.first().unwrap();
        let back = vertices.last().unwrap();
        assert!(
            float_eq(front.u, (test.top_left.x / texture_size.x) as f32),
            "{:?}",
            test.transform
        );
        assert!(
            float_eq(front.v, (test.top_left.y / texture_size.y) as f32),
            "{:?}",
            test.transform
        );
        assert!(
            float_eq(back.u, (test.bottom_right.x / texture_size.x) as f32),
            "{:?}",
            test.transform
        );
        assert!(
            float_eq(back.v, (test.bottom_right.y / texture_size.y) as f32),
            "{:?}",
            test.transform
        );
    }
}

// Further tests (expected values: the mesh's arithmetic and its spring,
// which settles towards 1).

#[test]
fn deformable_mesh_advance_settles_and_reset_clears() {
    use hyperwm_utils::animation::animation_manager::SpringCurve;

    let mut mesh = DeformableMesh::new(4);
    let previous = CBox::new(0.0, 0.0, 100.0, 100.0);
    let current = CBox::new(40.0, 0.0, 100.0, 100.0);
    mesh.on_position_update(&previous, &current, 1.0, None);
    assert!(!mesh.stable(0.01, 0.01));

    let spring = SpringCurve::default();
    for _ in 0..600 {
        mesh.advance(&spring, 1.0 / 60.0);
    }
    assert!(mesh.stable(0.01, 0.01));

    mesh.on_position_update(&previous, &current, 1.0, None);
    mesh.reset();
    assert!(mesh.stable(0.0, 0.0));
    assert_eq!(mesh.transformed_extents(&current), current);
}

#[test]
fn deformable_mesh_degenerate_boxes_are_ignored() {
    let mut mesh = DeformableMesh::new(4);
    mesh.on_position_update(
        &CBox::new(0.0, 0.0, 0.0, 10.0),
        &CBox::new(5.0, 0.0, 10.0, 10.0),
        1.0,
        None,
    );
    assert!(mesh.stable(0.0, 0.0));
    let b = CBox::new(0.0, 0.0, 10.0, 10.0);
    assert!(
        mesh.vertices_for_box(
            &b,
            &CBox::new(0.0, 0.0, 0.0, 10.0),
            &Vector2D::new(1.0, 1.0),
            1.0,
            Transform::Normal,
            &Vector2D::default()
        )
        .is_empty()
    );
    assert!(verts(&mesh, b, b, Vector2D::new(0.0, 1.0)).is_empty());
    // An undeformed mesh of n vertices per edge has (n - 1)^2 quads of 6 vertices.
    assert_eq!(verts(&mesh, b, b, Vector2D::new(10.0, 10.0)).len(), 9 * 6);
}
