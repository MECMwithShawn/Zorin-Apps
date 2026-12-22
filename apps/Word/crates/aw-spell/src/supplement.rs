//! Built-in English supplement: everyday computing words and product names that Word's
//! dictionary accepts but the Hunspell en_US list on Linux does not ("cybersecurity",
//! "rollout", "VMware", "PowerShell", "LANs" ...).
//!
//! Only words missing from the system en_US list are here (each was checked against
//! `/usr/share/hunspell/en_US.dic`). Casing follows Hunspell: an all-lower-case entry also
//! accepts its Title and UPPER forms; an entry with capitals accepts exactly that spelling
//! and its UPPER form. A possessive `'s` / `’s` is accepted on any entry.

use std::collections::HashSet;
use std::sync::LazyLock;

use crate::text::{self, Casing};

/// The words, one spelling each.
#[rustfmt::skip]
const WORDS: &[&str] = &[
    // General computing vocabulary.
    "backend", "chatbot", "chatbots", "codebase", "cyber", "cyberattack", "cyberattacks",
    "cybersecurity", "cyberthreat", "cyberthreats", "datacenter", "datacenters",
    "deduplication", "deprovisioning", "failover", "failovers", "filesystem", "filesystems",
    "frontend", "geolocation", "hostname", "hostnames", "hotfix", "hotfixes", "lifecycle",
    "lifecycles", "microservice", "microservices", "middleware", "multicast", "multifactor",
    "namespace", "namespaces", "offboarding", "onboarding", "passcode", "passcodes",
    "preconfigured", "reimage", "reimaged", "reimaging", "repo", "repos", "roadmap",
    "roadmaps", "rollout", "rollouts", "runtimes", "sandboxing", "serverless", "subnet",
    "subnets", "subnetting", "telework", "timeframe", "timeframes", "toolchain", "toolset",
    "toolsets", "unicast", "uptime", "virtualize", "virtualized", "virtualizing",
    "walkthrough", "webserver", "webservers", "wireframe",
    // Plurals of initialisms (the initialisms themselves are all capitals and skipped).
    "APIs", "CPUs", "GPUs", "ISPs", "LANs", "PDFs", "SLAs", "SOPs", "SSDs", "VLANs", "VMs",
    "VPNs", "WANs",
    // Products, platforms and organisations.
    "Ansible", "BitLocker", "CentOS", "Citrix", "DevOps", "DevSecOps", "DoD", "ESXi",
    "GitLab", "Gmail", "Grafana", "IaaS", "iCloud", "Intune", "iPadOS", "IPsec",
    "Kubernetes", "LinkedIn", "macOS", "McAfee", "nginx", "NoSQL", "OAuth", "OneDrive",
    "OneNote", "PaaS", "Postgres", "PowerShell", "SaaS", "ServiceNow", "Splunk",
    "TypeScript", "VBScript", "vCenter", "VMware", "vMotion", "vSphere", "WebEx", "Wi-Fi",
];

struct Sets {
    exact: HashSet<&'static str>,
    upper: HashSet<String>,
}

static SETS: LazyLock<Sets> = LazyLock::new(|| Sets {
    exact: WORDS.iter().copied().collect(),
    upper: WORDS.iter().map(|w| w.to_uppercase()).collect(),
});

/// Whether `word` is a supplement word (see the module docs for casing).
pub(crate) fn accepts(word: &str) -> bool {
    let word = text::normalize_apostrophes(word);
    let word = word
        .strip_suffix("'s")
        .filter(|stem| !stem.is_empty())
        .unwrap_or(&word);
    let sets = &*SETS;
    if sets.exact.contains(word) {
        return true;
    }
    match text::casing(word) {
        Casing::Title => sets.exact.contains(word.to_lowercase().as_str()),
        Casing::Upper => sets.upper.contains(word),
        Casing::Lower | Casing::Mixed => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn casing_follows_hunspell() {
        for ok in [
            "cybersecurity",
            "Cybersecurity",
            "CYBERSECURITY",
            "VMware",
            "VMWARE",
            "nginx",
            "Nginx",
            "LANs",
            "Wi-Fi",
            "PowerShell's",
            "VMware’s",
            "rollout's",
        ] {
            assert!(accepts(ok), "{ok}");
        }
        for bad in [
            "vmware",
            "Vmware",
            "powershell",
            "cyberSecurity",
            "lans",
            "'s",
            "",
            "rolout",
            "cybersecurities",
        ] {
            assert!(!accepts(bad), "{bad}");
        }
    }

    #[test]
    fn entries_are_unique_single_words() {
        let mut seen = HashSet::new();
        for w in WORDS {
            assert!(seen.insert(*w), "duplicate {w}");
            assert!(!w.is_empty() && !w.contains(char::is_whitespace), "{w:?}");
            // All-capital entries would never be checked (Word skips upper-case words).
            assert!(w.chars().any(char::is_lowercase), "{w}");
        }
    }
}
