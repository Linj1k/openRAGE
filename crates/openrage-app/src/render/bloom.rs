use super::blend_over;

/// Approximate the halo from visible emissive pixels with a separable blur.
pub(super) fn apply(rgba: &mut [u8], mut emission: Vec<[f32; 3]>, width: usize, height: usize, strength: f32) {
    if !emission.iter().any(|rgb| rgb.iter().any(|power| *power > 0.0)) {
        return;
    }
    let radius = (width.min(height) / 85).clamp(2, 20);
    let mut scratch = vec![[0.0; 3]; emission.len()];
    for _ in 0..2 {
        blur(&emission, &mut scratch, height, width, width, 1, radius);
        blur(&scratch, &mut emission, width, height, 1, width, radius);
    }
    for (pixel, power) in rgba.as_chunks_mut::<4>().0.iter_mut().zip(emission) {
        let power = power.map(|value| (value.max(0.0) * strength).min(1.0));
        let peak = power[0].max(power[1]).max(power[2]);
        let alpha = (255.0 * peak).round() as u8;
        if alpha > 0 {
            let [r, g, b] = power.map(|value| (255.0 * value / peak).round() as u8);
            blend_over(pixel, [r, g, b, alpha]);
        }
    }
}

fn blur(
    input: &[[f32; 3]],
    output: &mut [[f32; 3]],
    lines: usize,
    length: usize,
    line_stride: usize,
    step: usize,
    radius: usize,
) {
    let factor = 1.0 / (2 * radius + 1) as f32;
    for line in 0..lines {
        let start = line * line_stride;
        let mut sum = [0.0; 3];
        for i in 0..radius.min(length) {
            let pixel = input[start + i * step];
            sum = std::array::from_fn(|channel| sum[channel] + pixel[channel]);
        }
        for i in 0..length {
            if i + radius < length {
                let pixel = input[start + (i + radius) * step];
                sum = std::array::from_fn(|channel| sum[channel] + pixel[channel]);
            }
            output[start + i * step] = sum.map(|value| value * factor);
            if i >= radius {
                let pixel = input[start + (i - radius) * step];
                sum = std::array::from_fn(|channel| sum[channel] - pixel[channel]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visible_emission_adds_a_colored_halo_near_the_lamp() {
        let w = 48;
        let mut pixels = vec![0; w * w * 4];
        let mut emission = vec![[0.0; 3]; w * w];
        emission[24 * w + 24] = [8.0, 0.2, 0.0];
        apply(&mut pixels, emission, w, w, 1.5);
        let edge = pixels.as_chunks::<4>().0[24 * w + 22];
        assert!(edge[0] > edge[1] && edge[3] > 0);
        assert_eq!(pixels.as_chunks::<4>().0[0], [0; 4]);
    }
}
