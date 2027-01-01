use crate::sensors::{Group, Kind, Sensor, Snapshot};
use std::collections::{HashMap, HashSet, VecDeque};
use std::time::Instant;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum View {
    #[default]
    Electrical,
    Temperature,
    All,
    Memory,
    Cpu,
    Graphics,
    Hardware,
}
pub const TABS: [View; 6] = [
    View::Electrical,
    View::Temperature,
    View::All,
    View::Memory,
    View::Cpu,
    View::Graphics,
];
#[derive(Default)]
pub struct Model {
    pub snapshot: Snapshot,
    pub view: View,
    pub collapsed: HashSet<String>,
    trace_limit: usize,
    history: HashMap<(String, String), Stats>,
}
#[derive(Default)]
pub struct Stats {
    pub count: u64,
    pub min: f64,
    pub max: f64,
    pub avg: f64,
    stamp: Option<u64>,
    pub trace: VecDeque<(Instant, Option<f64>)>,
}
pub enum Row<'a> {
    Group(&'a Group, usize),
    Sensor(&'a Group, &'a Sensor, Option<&'a Sensor>),
}
impl Stats {
    fn observe(&mut self, s: &Sensor, at: Instant, limit: usize) {
        if s.value.is_some() && s.sample_ms.is_some() && s.sample_ms == self.stamp {
            return;
        }
        if limit > 0 {
            while self.trace.len() >= limit {
                self.trace.pop_front();
            }
            self.trace.push_back((at, s.value));
        }
        let Some(value) = s.value else { return };
        self.stamp = s.sample_ms;
        self.min = if self.count == 0 {
            value
        } else {
            self.min.min(value)
        };
        self.max = if self.count == 0 {
            value
        } else {
            self.max.max(value)
        };
        self.count += 1;
        self.avg += (value - self.avg) / self.count as f64;
    }
}
impl View {
    pub fn title(self) -> &'static str {
        match self {
            Self::Electrical => "Electrical",
            Self::Temperature => "Temperature",
            Self::All => "All sensors",
            Self::Memory => "Memory",
            Self::Cpu => "CPU",
            Self::Graphics => "Graphics",
            Self::Hardware => "Hardware",
        }
    }
    pub fn matches_section(self, kind: &str) -> bool {
        match self {
            Self::All | Self::Hardware => true,
            Self::Cpu => kind == "cpu",
            Self::Graphics => matches!(kind, "gpu" | "display"),
            Self::Memory => kind == "memory",
            Self::Temperature | Self::Electrical => false,
        }
    }
    pub fn matches_group(self, g: &Group) -> bool {
        match self {
            Self::Hardware => false,
            Self::Cpu => matches!(g.kind, "cpu" | "cpu_power"),
            Self::Graphics => matches!(g.kind, "gpu_summary" | "gpu"),
            Self::Memory => g.kind == "memory",
            _ => true,
        }
    }
    fn includes(self, r: &Sensor) -> bool {
        use Kind::*;
        match self {
            Self::Electrical => {
                matches!(
                    r.kind,
                    Power | Limit | Voltage | Vid | Current | CpuClock | Availability
                ) || r.is_psu_efficiency()
            }
            Self::Temperature => r.kind == Temperature,
            Self::Hardware => false,
            Self::All | Self::Memory | Self::Cpu | Self::Graphics => true,
        }
    }
}
impl Model {
    pub fn set_trace_limit(&mut self, limit: usize) {
        self.trace_limit = limit;
        for stats in self.history.values_mut() {
            stats.trace.drain(..stats.trace.len().saturating_sub(limit));
        }
    }
    pub fn update(&mut self, next: Snapshot) {
        // Only carry history across consecutive snapshots of the same physical signal.
        let at = Instant::now();
        let mut history = HashMap::new();
        for g in &next.groups {
            let prior = self.snapshot.groups.iter().find(|old| old.id == g.id);
            for r in &g.sensors {
                if matches!(r.method, "limit" | "contract") {
                    continue;
                }
                let key = (g.id.clone(), r.id.clone());
                let same = prior.is_some_and(|group| {
                    group.sensors.iter().any(|s| {
                        s.id == r.id
                            && s.kind == r.kind
                            && s.label == r.label
                            && s.source == r.source
                            && s.method == r.method
                            && s.scale == r.scale
                            && s.shared_policy == r.shared_policy
                    })
                });
                let mut stats = if same {
                    self.history.remove(&key).unwrap_or_default()
                } else {
                    Stats::default()
                };
                stats.observe(r, at, self.trace_limit);
                if stats.count > 0 {
                    history.insert(key, stats);
                }
            }
        }
        self.history = history;
        self.snapshot = next;
    }
    pub fn reset(&mut self) {
        self.history.clear();
        let now = std::mem::take(&mut self.snapshot);
        self.update(now);
    }
    pub fn stats(&self, g: &Group, r: &Sensor) -> Option<&Stats> {
        self.history.get(&(g.id.clone(), r.id.clone()))
    }
    pub fn groups(&self) -> impl Iterator<Item = &Group> {
        self.snapshot
            .groups
            .iter()
            .filter(|g| self.view.matches_group(g))
    }
    // Count measurements before folding devices or pairing two readings on one row.
    pub fn view_counts(&self) -> (usize, usize) {
        self.groups()
            .map(|g| g.sensors.iter().filter(|s| self.view.includes(s)).count())
            .filter(|&count| count > 0)
            .fold((0, 0), |(total, groups), count| (total + count, groups + 1))
    }
    pub fn rows(&self) -> Vec<Row<'_>> {
        self.rows_with_folds(true)
    }
    pub fn rows_with_folds(&self, fold: bool) -> Vec<Row<'_>> {
        let mut rows = vec![];
        for g in self.groups() {
            let mut pairs = HashMap::new();
            if matches!(self.view, View::All | View::Cpu) {
                for clock in &g.sensors {
                    if let Some(id) = clock.core_temp_id.as_deref()
                        && g.sensors
                            .iter()
                            .any(|t| t.id == id && t.kind == Kind::Temperature)
                    {
                        pairs.insert(id, clock);
                    }
                }
            }
            let visible: Vec<_> = g
                .sensors
                .iter()
                .filter(|s| {
                    self.view.includes(s)
                        && !s
                            .core_temp_id
                            .as_ref()
                            .is_some_and(|id| pairs.contains_key(id.as_str()))
                })
                .collect();
            if visible.is_empty() {
                continue;
            }
            rows.push(Row::Group(g, visible.len()));
            if !fold || !self.collapsed.contains(&g.id) {
                rows.extend(
                    visible
                        .into_iter()
                        .map(|s| Row::Sensor(g, s, pairs.get(s.id.as_str()).copied())),
                );
            }
        }
        rows
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn sample(value: f64, stamp: u64) -> Snapshot {
        let mut g = Group::new("pkg", "cpu", "CPU", "");
        let mut r = Sensor::new(
            "pkg",
            "Package",
            Kind::Power,
            Ok(value),
            "rapl_service",
            "service",
        );
        r.sample_ms = Some(stamp);
        let mut clock = Sensor::new(
            "c",
            "Core 3 frequency",
            Kind::CpuClock,
            Ok(3100.),
            "reading",
            "policy",
        );
        clock.core_temp_id = Some("t".into());
        g.sensors = vec![
            r,
            Sensor::new("t", "Core 3", Kind::Temperature, Ok(40.), "reading", "cpu"),
            clock,
            Sensor::new("cap", "Limit", Kind::Limit, Ok(150.), "limit", "cap"),
            Sensor::new(
                "other",
                "Other clock",
                Kind::CpuClock,
                Ok(3300.),
                "scaling_clock",
                "policy4",
            ),
        ];
        Snapshot {
            groups: vec![g],
            ..Snapshot::default()
        }
    }
    #[test]
    fn history_is_shared_and_deduplicates_sampler_stamps() {
        let mut m = Model::default();
        m.update(sample(50., 1));
        m.view = View::Memory;
        m.update(sample(50., 1));
        m.update(sample(70., 2));
        let g = &m.snapshot.groups[0];
        let h = m.stats(g, &g.sensors[0]).unwrap();
        assert_eq!((h.count, h.min, h.max, h.avg), (2, 50., 70., 60.));
        assert!(m.stats(g, &g.sensors[3]).is_none());
        let mut s = sample(60., 3);
        s.groups[0].sensors[2].shared_policy = true;
        m.update(s);
        let g = &m.snapshot.groups[0];
        assert_eq!(m.stats(g, &g.sensors[2]).unwrap().count, 1);
        m.update(Snapshot::default());
        assert!(m.history.is_empty());
    }
    #[test]
    fn clocks_pair_in_all_and_cpu_and_unmatched_clocks_survive() {
        let mut m = Model::default();
        m.update(sample(50., 1));
        assert_eq!(m.rows().len(), 5);
        m.view = View::Temperature;
        assert!(matches!(
            m.rows().as_slice(),
            [Row::Group(_, 1), Row::Sensor(_, _, None)]
        ));
        for view in [View::All, View::Cpu] {
            m.view = view;
            assert_eq!(m.rows().len(), 5);
            assert!(matches!(m.rows()[2], Row::Sensor(_, _, Some(_))));
        }
        m.collapsed.insert("pkg".into());
        assert_eq!(m.rows().len(), 1);
    }

    #[test]
    fn graph_uses_publications_not_redraws_and_breaks_at_missing_samples() {
        let mut m = Model::default();
        m.set_trace_limit(3);
        let values = |model: &Model| {
            let g = &model.snapshot.groups[0];
            model
                .stats(g, &g.sensors[0])
                .unwrap()
                .trace
                .iter()
                .map(|(_, v)| *v)
                .collect::<Vec<_>>()
        };
        m.update(sample(50., 1));
        m.update(sample(50., 1));
        m.update(sample(52.4, 2));
        let mut missing = sample(0., 3);
        missing.groups[0].sensors[0].value = None;
        m.update(missing);
        assert_eq!(values(&m), vec![Some(50.), Some(52.4), None]);
        m.update(sample(81., 4));
        assert_eq!(values(&m), vec![Some(52.4), None, Some(81.)]);
        assert_eq!(
            m.stats(&m.snapshot.groups[0], &m.snapshot.groups[0].sensors[0])
                .unwrap()
                .count,
            3
        );
        let mut next = sample(49., 5);
        next.groups[0].sensors[0].source = "other".into();
        m.update(next);
        assert_eq!(values(&m), vec![Some(49.)]);
        m.reset();
        assert_eq!(values(&m), vec![Some(49.)]);
    }
}
