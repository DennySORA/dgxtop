//! An adaptive arithmetic coder for answers of yes and no. An answer that
//! comes as expected takes a small part of a bit.

/// How likely a yes is where this is asked, learned as it goes.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Chance {
    /// Of 65,536.
    of_yes: u16,
    asked: u8,
}

impl Chance {
    pub(crate) const EVEN: Self = Self {
        of_yes: 1 << 15,
        asked: 0,
    };
    /// From so many answers on it learns no slower.
    const STEADY: u8 = 32;
    /// Never certain, so that every answer can be told.
    const LEAST: u32 = 48;

    fn learn(&mut self, yes: bool) {
        let slowness = 2 * u32::from(self.asked) + 3;
        self.asked = self.asked.saturating_add(1).min(Self::STEADY);
        let of_yes = u32::from(self.of_yes);
        let of_no = u32::from(u16::MAX) - of_yes;
        let next = if yes {
            of_yes + 2 * of_no / slowness
        } else {
            of_yes - 2 * of_yes / slowness
        };
        let next = next.clamp(Self::LEAST, u32::from(u16::MAX) - Self::LEAST);
        self.of_yes = u16::try_from(next).unwrap_or(1 << 15);
    }
}

/// Tells answers to a writer or hears them from a reader, so that what is
/// written and what is read have one description.
pub(crate) trait Coder {
    /// The answer: `yes` for a writer; a reader hears it.
    fn ask(&mut self, chance: &mut Chance, yes: bool) -> bool;
}

/// The numbers that all answers so far leave.
#[derive(Debug)]
struct Interval {
    low: u32,
    high: u32,
}

impl Interval {
    const WHOLE: Self = Self {
        low: 0,
        high: u32::MAX,
    };

    /// The last number of those that say yes.
    fn split(&self, chance: Chance) -> u32 {
        let width = u64::from(self.high - self.low);
        let of_yes = (width * u64::from(chance.of_yes)) >> 16;
        self.low + u32::try_from(of_yes).unwrap_or(0)
    }

    const fn take(&mut self, split: u32, yes: bool) {
        if yes {
            self.high = split;
        } else {
            self.low = split + 1;
        }
    }

    /// The first byte, once no answer can change it any more.
    const fn settled(&mut self) -> Option<u8> {
        let [byte, ..] = self.low.to_be_bytes();
        if byte != self.high.to_be_bytes()[0] {
            return None;
        }
        self.low <<= 8;
        self.high = self.high << 8 | 0xff;
        Some(byte)
    }
}

#[derive(Debug)]
pub(crate) struct Writer {
    interval: Interval,
    bytes: Vec<u8>,
}

impl Writer {
    pub(crate) const fn new() -> Self {
        Self {
            interval: Interval::WHOLE,
            bytes: Vec::new(),
        }
    }

    /// What was written. A reader goes on with zeros at its end, so those
    /// are left out.
    pub(crate) fn finish(mut self) -> Vec<u8> {
        let [byte, ..] = self.interval.low.to_be_bytes();
        if self.interval.low > 0 {
            // The interval holds more than one first byte.
            self.bytes.push(byte + 1);
        }
        let end = self.bytes.iter().rposition(|byte| *byte != 0);
        self.bytes.truncate(end.map_or(0, |end| end + 1));
        self.bytes
    }
}

impl Coder for Writer {
    fn ask(&mut self, chance: &mut Chance, yes: bool) -> bool {
        self.interval.take(self.interval.split(*chance), yes);
        chance.learn(yes);
        while let Some(byte) = self.interval.settled() {
            self.bytes.push(byte);
        }
        yes
    }
}

/// Bytes that no writer wrote give other answers, nothing worse.
#[derive(Debug)]
pub(crate) struct Reader<'a> {
    interval: Interval,
    number: u32,
    bytes: std::slice::Iter<'a, u8>,
}

impl<'a> Reader<'a> {
    pub(crate) fn new(bytes: &'a [u8]) -> Self {
        let mut reader = Self {
            interval: Interval::WHOLE,
            number: 0,
            bytes: bytes.iter(),
        };
        for _ in 0..4 {
            reader.shift();
        }
        reader
    }

    fn shift(&mut self) {
        let byte = self.bytes.next().copied().unwrap_or(0);
        self.number = self.number << 8 | u32::from(byte);
    }
}

impl Coder for Reader<'_> {
    fn ask(&mut self, chance: &mut Chance, _: bool) -> bool {
        let split = self.interval.split(*chance);
        let yes = self.number <= split;
        self.interval.take(split, yes);
        chance.learn(yes);
        while self.interval.settled().is_some() {
            self.shift();
        }
        yes
    }
}
