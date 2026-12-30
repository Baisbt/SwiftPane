use super::engine::split_mix64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Bounds {
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
}

impl Bounds {
    fn clearance(self, other: &Self) -> i32 {
        (other.left - self.left - self.width)
            .max(self.left - other.left - other.width)
            .max(other.top - self.top - self.height)
            .max(self.top - other.top - other.height)
    }
}

pub(super) fn place(
    work: (i32, i32),
    size: (i32, i32),
    seed: u32,
    occupied: &[Bounds],
) -> Option<Bounds> {
    let short = work.0.min(work.1);
    let edge = (short / 45).max(2);
    let max_left = work.0 - size.0 - edge;
    let max_top = work.1 - size.1 - edge;
    if max_left < edge || max_top < edge {
        return None;
    }
    let gap = (short / 40).max(8);
    let mut best = None;
    let mut distance = gap - 1;
    let mut consider = |left: i32, top: i32| {
        let candidate = Bounds {
            left: left.clamp(edge, max_left),
            top: top.clamp(edge, max_top),
            width: size.0,
            height: size.1,
        };
        let clearance = occupied
            .iter()
            .map(|other| candidate.clearance(other))
            .min()
            .unwrap_or(i32::MAX);
        if clearance > distance {
            distance = clearance;
            best = Some(candidate);
        }
        (clearance >= short / 8 && clearance >= gap).then_some(candidate)
    };
    let mut random = u64::from(seed);
    let mut coordinate = |limit: i32| {
        random = split_mix64(random);
        edge + (((random >> 32) * (limit - edge + 1) as u64) >> 32) as i32
    };
    for _ in 0..24 {
        if let Some(bounds) = consider(coordinate(max_left), coordinate(max_top)) {
            return Some(bounds);
        }
    }
    for left in
        std::iter::once(edge).chain(occupied.iter().map(|rect| rect.left + rect.width + gap))
    {
        for top in
            std::iter::once(edge).chain(occupied.iter().map(|rect| rect.top + rect.height + gap))
        {
            consider(left, top);
        }
    }
    best
}

pub(super) fn row_break(letters: &[(char, f32)], max_width: f32) -> usize {
    let total: f32 = letters.iter().map(|(_, width)| width).sum();
    if total <= max_width * 1.10 || letters.len() < 2 {
        return letters.len();
    }
    let mut width = 0.;
    let mut best = (f32::INFINITY, 1);
    for (index, &(letter, advance)) in letters[..letters.len() - 1].iter().enumerate() {
        width += advance;
        let distance = (width - total * 0.5).abs();
        let next = letters[index + 1].0;
        let split_word = (letter.is_ascii_alphanumeric() && next.is_ascii_alphanumeric())
            || next.is_whitespace();
        let penalty = if split_word {
            total * 0.2
        } else if "，。！？；、,.!?」".contains(next) {
            total * 0.15
        } else {
            0.
        };
        if distance + penalty <= best.0 {
            best = (distance + penalty, index + 1);
        }
    }
    best.1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_are_stable_spread_out_and_inside_work_area() {
        let mut quadrants = [0; 4];
        for seed in 0..200 {
            let work = (1920, 1032);
            let size = (540, 160);
            let first = place(work, size, seed, &[]).unwrap();
            assert_eq!(place(work, size, seed, &[]), Some(first));
            let quadrant =
                usize::from(first.left + 270 > 960) + 2 * usize::from(first.top + 80 > 516);
            quadrants[quadrant] += 1;

            let mut occupied = vec![first];
            for offset in 1..4 {
                let bounds = place(work, size, seed + offset, &occupied).unwrap();
                assert!(bounds.left > 0 && bounds.top > 0);
                assert!(bounds.left + bounds.width < work.0 && bounds.top + bounds.height < work.1);
                assert!(occupied.iter().all(|other| bounds.clearance(other) >= 25));
                occupied.push(bounds);
            }
        }
        assert!(quadrants.iter().all(|&count| count > 20));
    }

    #[test]
    fn never_stacks_text_when_the_screen_is_full() {
        let work = (800, 550);
        let size = (720, 350);
        let first = place(work, size, 1, &[]).unwrap();
        assert!(place(work, size, 2, &[first]).is_none());
        assert!(place(work, (920, 100), 3, &[]).is_none());
    }

    #[test]
    fn wrapping_prefers_word_boundaries_and_preserves_short_lines() {
        let letters: Vec<_> = "Aurora beside the sea"
            .chars()
            .map(|ch| (ch, 12.))
            .collect();
        assert_eq!(row_break(&letters, 160.), 14);
        assert_eq!(row_break(&letters, 300.), letters.len());
        let cjk: Vec<_> = "沿着星光看见海岸".chars().map(|ch| (ch, 26.)).collect();
        assert_eq!(row_break(&cjk, 140.), 4);
    }
}
