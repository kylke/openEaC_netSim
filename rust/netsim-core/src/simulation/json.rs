// SPDX-License-Identifier: Apache-2.0
//! The events and infos of a Simulation as JSON, as the Python netsim's
//! dicts read (`docs/design/simulation.md`, Events): what the GUI sends.

use std::fmt::Write;

use super::run::{EcuInfo, Event, SimulationInfo, Timing};
use crate::pyfmt::json_str;

fn opt_str(out: &mut String, s: Option<&str>) {
    match s {
        Some(s) => json_str(s, out),
        None => out.push_str("null"),
    }
}

fn str_list<'a>(out: &mut String, items: impl IntoIterator<Item = &'a str>) {
    out.push('[');
    for (i, item) in items.into_iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        json_str(item, out);
    }
    out.push(']');
}

impl EcuInfo {
    /// Its fields, without the braces: `"application": ..., "ended_mid_run": ...`.
    fn write_fields(&self, out: &mut String) {
        out.push_str("\"application\": ");
        json_str(&self.application, out);
        out.push_str(", \"ecu\": ");
        json_str(&self.ecu, out);
        out.push_str(", \"manifest\": ");
        json_str(&self.manifest.to_string_lossy(), out);
        let _ = write!(out, ", \"attach\": {}, \"buses\": ", self.attach);
        str_list(out, self.buses.iter().map(String::as_str));
        out.push_str(", \"state\": ");
        json_str(self.state.name(), out);
        out.push_str(", \"reason\": ");
        opt_str(out, self.reason.as_deref());
        out.push_str(", \"failure\": ");
        opt_str(out, self.failure.map(|f| f.name()));
        out.push_str(", \"frames_sent_by\": ");
        opt_str(out, self.frames_sent_by.map(|f| f.name()));
        let _ = write!(out, ", \"ended_mid_run\": {}, \"dropped\": {{", self.ended_mid_run);
        for (i, (bus, n)) in self.dropped.iter().enumerate() {
            if i > 0 {
                out.push_str(", ");
            }
            json_str(bus, out);
            let _ = write!(out, ": {n}");
        }
        out.push('}');
    }

    /// As Python's `EcuUnderTest.info()`.
    pub fn to_json(&self) -> String {
        let mut out = String::from("{");
        self.write_fields(&mut out);
        out.push('}');
        out
    }
}

impl Timing {
    /// `"late_ms": 0.4, "skipped": 0`, without the braces.
    fn write_fields(&self, out: &mut String) {
        let _ = write!(
            out,
            "\"late_ms\": {:.1}, \"skipped\": {}",
            self.late.as_secs_f64() * 1000.0,
            self.skipped
        );
    }
}

impl SimulationInfo {
    /// As Python's `Simulation.info()`.
    pub fn to_json(&self) -> String {
        let mut out = String::from("{\"state\": ");
        json_str(self.state.name(), &mut out);
        out.push_str(", \"network\": {\"name\": ");
        json_str(&self.network_name, &mut out);
        out.push_str(", \"contributors\": ");
        str_list(&mut out, self.contributors.iter().map(String::as_str));
        out.push_str(", \"buses\": ");
        str_list(&mut out, self.buses.iter().map(String::as_str));
        let _ = write!(out, "}}, \"rest_of_bus\": {}, \"ecus\": [", self.rest_of_bus);
        for (i, e) in self.ecus.iter().enumerate() {
            if i > 0 {
                out.push_str(", ");
            }
            out.push_str(&e.to_json());
        }
        out.push_str("], \"timing\": ");
        match &self.timing {
            Some(t) => {
                out.push('{');
                t.write_fields(&mut out);
                out.push('}');
            }
            None => out.push_str("null"),
        }
        out.push('}');
        out
    }
}

impl Event {
    /// The event as the Python netsim's dict reads, as one JSON object;
    /// those Python had not: `{"type": "lagged", "count": n}`,
    /// `{"type": "timing", "late_ms": 0.4, "skipped": 0}`.
    pub fn to_json(&self) -> String {
        let mut out = String::with_capacity(256);
        self.write_json(&mut out);
        out
    }

    pub fn write_json(&self, out: &mut String) {
        out.push_str("{\"type\": ");
        match self {
            Event::Simulation(state) => {
                out.push_str("\"simulation\", \"state\": ");
                json_str(state.name(), out);
            }
            Event::Ecu(info) => {
                out.push_str("\"ecu\", ");
                info.write_fields(out);
            }
            Event::Trace(entry) => {
                out.push_str("\"trace\", \"entry\": ");
                entry.write_json(out);
            }
            Event::Console { application, line } => {
                out.push_str("\"console\", \"application\": ");
                json_str(application, out);
                out.push_str(", \"line\": ");
                json_str(line, out);
            }
            Event::Note { application, text } => {
                out.push_str("\"note\", \"application\": ");
                opt_str(out, application.as_deref());
                out.push_str(", \"text\": ");
                json_str(text, out);
            }
            Event::Lagged(count) => {
                let _ = write!(out, "\"lagged\", \"count\": {count}");
            }
            Event::Timing(timing) => {
                out.push_str("\"timing\", ");
                timing.write_fields(out);
            }
        }
        out.push('}');
    }
}
