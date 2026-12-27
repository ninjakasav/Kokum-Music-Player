//! The outputs as Settings lists them.

use kokum_player::Device;

#[derive(Debug, PartialEq, Eq)]
pub struct Choices {
    /// The first one is the system's default; the devices follow in their order.
    pub names: Vec<String>,
    pub chosen: usize,
    /// The chosen device isn't there. Its name comes last.
    pub missing: bool,
}

pub fn choices(chosen: Option<&Device>, devices: &[Device]) -> Choices {
    let mut names = vec!["System default".to_owned()];
    names.extend(devices.iter().map(|d| d.label.clone()));
    let Some(device) = chosen else { return Choices { names, chosen: 0, missing: false } };
    let place = device.find(devices).and_then(|found| devices.iter().position(|d| d == found));
    if let Some(place) = place {
        return Choices { names, chosen: place + 1, missing: false };
    }
    names.push(format!("{} (not connected)", device.label));
    Choices { chosen: names.len() - 1, names, missing: true }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_device_stays_chosen() {
        let device = |name: &str, label: &str| Device { name: name.into(), label: label.into() };
        let devices = [device("p/a", "Speakers"), device("p/b", "Receiver")];
        let shown = |chosen: Option<Device>| choices(chosen.as_ref(), &devices);
        let names = ["System default", "Speakers", "Receiver"].map(String::from).to_vec();
        assert_eq!(shown(None), Choices { names: names.clone(), chosen: 0, missing: false });
        assert_eq!(
            shown(Some(devices[1].clone())),
            Choices { names: names.clone(), chosen: 2, missing: false }
        );
        let gone = shown(Some(device("p/c", "Headphones")));
        assert_eq!((gone.chosen, gone.missing), (3, true));
        assert_eq!(gone.names[3], "Headphones (not connected)");
        assert_eq!(gone.names[..3], names);
    }
}
