//! Manual order as text keys. A key can always be placed between two others,
//! so moving one item changes only that item.

const DIGITS: &[u8; 62] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";

fn digit(byte: u8) -> usize {
    DIGITS.iter().position(|d| *d == byte).unwrap_or(0)
}

/// `count` ascending keys.
pub fn spread(count: usize) -> Vec<String> {
    let mut width = 1;
    while DIGITS.len().pow(width) <= count {
        width += 1;
    }
    (0..count)
        .map(|index| {
            let mut key: Vec<u8> = (0..width)
                .rev()
                .map(|place| DIGITS[index / DIGITS.len().pow(place) % DIGITS.len()])
                .collect();
            // Leaves room before the first key and never ends in the lowest digit.
            key.push(b'V');
            key.into_iter().map(char::from).collect()
        })
        .collect()
}

/// A key after `low` and before `high`. Requires `low < high`, and that neither
/// ends in "0", which holds for every key made here.
pub fn between(low: Option<&str>, high: Option<&str>) -> String {
    let low = low.unwrap_or("").as_bytes();
    let mut high = high.map(str::as_bytes);
    let mut key = String::new();
    for place in 0.. {
        let from = low.get(place).map_or(0, |b| digit(*b));
        let to = high.map_or(DIGITS.len(), |h| h.get(place).map_or(DIGITS.len(), |b| digit(*b)));
        if to > from + 1 {
            key.push(DIGITS[from.midpoint(to)].into());
            break;
        }
        key.push(DIGITS[from].into());
        if to > from {
            // Already smaller than `high`; only `low` matters from here on.
            high = None;
        }
    }
    key
}

/// Whether `keys` can be used as they are.
pub fn is_valid<'a>(keys: impl IntoIterator<Item = &'a str>) -> bool {
    let mut previous = "";
    keys.into_iter().all(|key| {
        let ok = key > previous && !key.ends_with('0') && key.bytes().all(|b| DIGITS.contains(&b));
        previous = key;
        ok
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn there_is_always_room() {
        for count in [0, 1, 61, 62, 63, 5000] {
            let keys = spread(count);
            assert_eq!(keys.len(), count);
            assert!(is_valid(keys.iter().map(String::as_str)));
        }
        // Insert at pseudo-random places, and very often at the same place.
        let mut keys = spread(3);
        let mut seed = 7_usize;
        for round in 0..3000 {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            let at = match round % 4 {
                0 => 0,
                1 => keys.len(),
                2 => 1,
                _ => (seed >> 33) % (keys.len() + 1),
            };
            let low = at.checked_sub(1).map(|i| keys[i].as_str());
            let key = between(low, keys.get(at).map(String::as_str));
            keys.insert(at, key);
        }
        assert!(is_valid(keys.iter().map(String::as_str)));
    }
}
