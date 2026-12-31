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

    fn overlap_area(self, other: &Self) -> i64 {
        let width =
            (self.left + self.width).min(other.left + other.width) - self.left.max(other.left);
        let height =
            (self.top + self.height).min(other.top + other.height) - self.top.max(other.top);
        i64::from(width.max(0)) * i64::from(height.max(0))
    }
}

#[cfg(test)]
fn place(work: (i32, i32), size: (i32, i32), seed: u32, occupied: &[Bounds]) -> Option<Bounds> {
    place_avoiding(work, size, seed, occupied, &[])
}

pub(super) fn place_avoiding(
    work: (i32, i32),
    size: (i32, i32),
    seed: u32,
    occupied: &[Bounds],
    avoid: &[Bounds],
) -> Option<Bounds> {
    let short = work.0.min(work.1);
    let edge = (short / 45).max(2);
    let max_left = work.0 - size.0 - edge;
    let max_top = work.1 - size.1 - edge;
    if max_left < edge || max_top < edge {
        return None;
    }
    let gap = (short / 40).max(8);
    let spread = (short / 8).max(gap);
    let mut clear_best: Option<(i32, Bounds)> = None;
    let mut overlap_best: Option<(i64, i32, Bounds)> = None;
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
        let overlap: i64 = avoid
            .iter()
            .map(|other| candidate.overlap_area(other))
            .sum();
        if clearance >= gap {
            if overlap == 0 {
                if clearance > clear_best.map_or(i32::MIN, |(distance, _)| distance) {
                    clear_best = Some((clearance, candidate));
                }
            } else if overlap_best.is_none_or(|(area, distance, _)| {
                overlap < area || (overlap == area && clearance > distance)
            }) {
                overlap_best = Some((overlap, clearance, candidate));
            }
        }
        (overlap == 0 && clearance >= spread).then_some(candidate)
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
    let mut lefts = vec![edge];
    let mut tops = vec![edge];
    for rect in occupied.iter().chain(avoid) {
        lefts.push(rect.left + rect.width + gap);
        lefts.push(rect.left - size.0);
        tops.push(rect.top + rect.height + gap);
        tops.push(rect.top - size.1);
    }
    for &left in &lefts {
        for &top in &tops {
            consider(left, top);
        }
    }
    clear_best
        .map(|(_, bounds)| bounds)
        .or_else(|| overlap_best.map(|(_, _, bounds)| bounds))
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
    fn soft_obstacles_are_avoided_without_changing_plain_layout() {
        let work = (1920, 1032);
        let size = (540, 160);
        for seed in 0..80 {
            let base = place(work, size, seed, &[]).unwrap();
            assert_eq!(place_avoiding(work, size, seed, &[], &[]), Some(base));
            let obstacle = Bounds {
                left: base.left + base.width / 2 - 60,
                top: base.top + base.height / 2 - 60,
                width: 120,
                height: 120,
            };
            let placed = place_avoiding(work, size, seed, &[], &[obstacle]).unwrap();
            assert_eq!(placed.overlap_area(&obstacle), 0);
            assert_ne!(placed, base);
            assert!(placed.left >= 0 && placed.top >= 0);
            assert!(placed.left + placed.width <= work.0 && placed.top + placed.height <= work.1);
        }
    }

    #[test]
    fn saturated_obstacles_fall_back_to_minimum_overlap_without_stacking() {
        let work = (800, 550);
        let size = (300, 100);
        let blocked = Bounds {
            left: 0,
            top: 0,
            width: work.0,
            height: work.1,
        };
        let placed = place_avoiding(work, size, 7, &[], &[blocked]).unwrap();
        assert!(placed.overlap_area(&blocked) > 0);

        let first = place(work, size, 1, &[]).unwrap();
        let second = place_avoiding(work, size, 2, &[first], &[blocked]).unwrap();
        assert!(second.clearance(&first) >= (work.0.min(work.1) / 40).max(8));
        let dense = place((800, 550), (720, 350), 1, &[]).unwrap();
        assert!(place_avoiding((800, 550), (720, 350), 2, &[dense], &[blocked]).is_none());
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
