// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// `elapsed` is in seconds as `f32` (it may be negative, which
// `std::time::Duration` cannot express).

use super::animation_manager::SpringCurve;

pub fn advance_spring(value: &mut f32, velocity: &mut f32, spring: &SpringCurve, elapsed: f32) {
    let dt = elapsed.max(0.0);
    if dt <= 0.0 {
        return;
    }

    let mass = spring.mass.max(0.0001);
    let stiffness = spring.stiffness.max(0.0001);
    let damping = spring.damping.max(0.0);

    let displacement = *value - 1.0;
    let omega0 = (stiffness / mass).sqrt();
    let gamma = damping / (2.0 * mass);

    if gamma < omega0 {
        let omegad = ((omega0 * omega0) - (gamma * gamma)).sqrt();
        let exp = (-gamma * dt).exp();
        let sin = (omegad * dt).sin();
        let cos = (omegad * dt).cos();

        let new_displacement =
            exp * ((displacement * cos) + (((*velocity + (gamma * displacement)) / omegad) * sin));
        let new_velocity = exp
            * ((*velocity * cos)
                - (((gamma * *velocity) + (omega0 * omega0 * displacement)) / omegad) * sin);

        *value = 1.0 + new_displacement;
        *velocity = new_velocity;
        return;
    }

    let critical_epsilon = omega0.max(1.0) * 0.0001;
    if (gamma - omega0).abs() <= critical_epsilon {
        let exp = (-gamma * dt).exp();
        let b = *velocity + (gamma * displacement);

        *value = 1.0 + (exp * (displacement + (b * dt)));
        *velocity = exp * (*velocity - (gamma * b * dt));
        return;
    }

    let root = ((gamma * gamma) - (omega0 * omega0)).sqrt();
    let r1 = -gamma + root;
    let r2 = -gamma - root;
    let a = (*velocity - (r2 * displacement)) / (r1 - r2);
    let b = displacement - a;
    let e1 = (r1 * dt).exp();
    let e2 = (r2 * dt).exp();

    *value = 1.0 + (a * e1) + (b * e2);
    *velocity = (a * r1 * e1) + (b * r2 * e2);
}
