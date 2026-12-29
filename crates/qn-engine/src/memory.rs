//! What the engines hold in memory, by what it is for: the numbers behind
//! the log window's memory page (docs/ARCHITECTURE.md, "Memory").

use serde::Serialize;

use crate::store::ChannelStore;

/// What one engine holds, in bytes. Room its lists keep for later counts
/// too: it is memory all the same.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct EngineMemory {
    /// Channels with waveforms, and their samples.
    pub channels: usize,
    pub samples: usize,
    /// The samples, and the room in their buffers without samples.
    pub waveforms: usize,
    pub waveforms_spare: usize,
    /// What the rows and drum records on screen keep of their waveforms.
    pub drawing: DrawingMemory,
    /// A pick, location or magnitude is being worked out: its own data is
    /// not counted here, and goes when it ends.
    pub analysing: bool,
    /// The fields of the tsunami simulations whose tabs are open.
    pub simulations: usize,
    /// A simulation runs: its own arrays are not counted here, and go when it
    /// ends.
    pub simulating: bool,
}

/// What is kept so that drawing again is quick, in bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct DrawingMemory {
    /// Rows and drum records that keep something.
    pub rows: usize,
    /// The smallest and largest sample of every stretch, for zooming out.
    pub levels: usize,
    /// Columns and lines as drawn, filtered or not.
    pub columns: usize,
    /// Spectrograms, spectra and particle motions.
    pub spectra: usize,
}

impl std::ops::AddAssign for DrawingMemory {
    fn add_assign(&mut self, other: Self) {
        self.rows += other.rows;
        self.levels += other.levels;
        self.columns += other.columns;
        self.spectra += other.spectra;
    }
}

/// The 3-D travel-time tables every engine shares.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct TableMemory {
    pub stations: usize,
    /// Bytes held in memory.
    pub held: usize,
    /// Bytes read in place from the tables' files: the system loads and
    /// drops them as it sees fit, and does not count them as the program's.
    pub mapped: usize,
}

impl EngineMemory {
    /// The waveforms of `store` and what is drawn of them.
    pub(crate) fn of(store: &ChannelStore, drawing: DrawingMemory, analysing: bool) -> Self {
        let mut memory = Self {
            drawing,
            analysing,
            ..Self::default()
        };
        for buffer in store.buffers().filter(|buffer| !buffer.is_empty()) {
            let (all, spare) = buffer.buffer_bytes();
            memory.channels += 1;
            memory.samples += buffer.total_samples();
            memory.waveforms += all - spare;
            memory.waveforms_spare += spare;
        }
        memory
    }

    /// Everything counted.
    pub fn bytes(&self) -> usize {
        let DrawingMemory {
            levels,
            columns,
            spectra,
            ..
        } = self.drawing;
        self.waveforms + self.waveforms_spare + levels + columns + spectra + self.simulations
    }
}

/// The bytes `list` keeps for its items.
pub(crate) fn list_bytes<T>(list: &Vec<T>) -> usize {
    list.capacity() * size_of::<T>()
}

#[cfg(test)]
mod tests {
    use qn_core::{Nslc, Trace};

    use super::*;

    #[test]
    fn the_waveforms_of_a_store_are_counted_with_their_spare_room() {
        let mut store = ChannelStore::new();
        for cha in ["HNZ", "HNN"] {
            let nslc = Nslc::new("TW", "NACB", "", cha);
            store.insert_live(
                Trace::new(nslc, 1.7e9, 100.0, vec![1.0; 6000]),
                1.7e9 + 60.0,
            );
        }
        let drawing = DrawingMemory {
            rows: 2,
            levels: 10,
            columns: 20,
            spectra: 30,
        };
        let memory = EngineMemory::of(&store, drawing, true);
        assert_eq!((memory.channels, memory.samples), (2, 12_000));
        assert_eq!(memory.waveforms, 4 * 12_000);
        assert_eq!(memory.drawing, drawing);
        assert!(memory.analysing);
        assert_eq!(
            memory.bytes(),
            memory.waveforms + memory.waveforms_spare + 60
        );
    }

    #[test]
    fn a_list_counts_its_room_too() {
        let mut list: Vec<u64> = Vec::with_capacity(10);
        list.push(1);
        assert_eq!(list_bytes(&list), 80);
    }
}
