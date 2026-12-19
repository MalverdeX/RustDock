use super::*;
use windows::{
    core::Result,
    Networking::Connectivity::{NetworkConnectivityLevel as Level, NetworkInformation},
    Win32::{
        Media::Audio::{
            eMultimedia, eRender, Endpoints::IAudioEndpointVolume, IMMDeviceEnumerator,
            MMDeviceEnumerator,
        },
        System::Com::{CoCreateInstance, CLSCTX_ALL},
    },
};

#[derive(Default, Clone, PartialEq, Debug)]
pub struct Live {
    pub sound: Option<(u8, bool)>,
    pub net: Option<Network>,
}
unsafe fn output() -> Result<IAudioEndpointVolume> {
    let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
    devices
        .GetDefaultAudioEndpoint(eRender, eMultimedia)?
        .Activate(CLSCTX_ALL, None)
}
pub unsafe fn read_audio() -> Result<(u8, bool)> {
    let dev = output()?;
    Ok((
        (dev.GetMasterVolumeLevelScalar()? * 100.).round() as u8,
        dev.GetMute()?.as_bool(),
    ))
}

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
enum Link {
    Ethernet,
    Wifi,
    Other,
    #[default]
    Offline,
}
#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Network {
    cable: bool,
    bars: Option<u8>,
    other: bool,
    route: Link,
}
fn link(p: &windows::Networking::Connectivity::ConnectionProfile) -> Link {
    match p.NetworkAdapter().and_then(|a| a.IanaInterfaceType()) {
        Ok(6) => Link::Ethernet,
        Ok(71) => Link::Wifi,
        _ if p.IsWlanConnectionProfile().unwrap_or(false) => Link::Wifi,
        _ => Link::Other,
    }
}
impl Network {
    fn record(&mut self, kind: Link, online: bool, bars: u8, preferred: bool) {
        match kind {
            Link::Wifi => self.bars = Some(bars),
            Link::Ethernet => self.cable = true,
            Link::Other => self.other = true,
            Link::Offline => return,
        }
        if online && (preferred || self.route == Link::Offline) {
            self.route = kind;
        }
    }
    fn title(self) -> String {
        if self.cable && self.bars.is_some() {
            return "Cable + Wi-Fi".into();
        }
        if self.cable {
            return "Ethernet".into();
        }
        match self.bars {
            Some(n @ 0..=5) => format!("Wi-Fi · {n}/5"),
            Some(_) => "Wi-Fi".into(),
            None if self.other => "Red".into(),
            None => "Sin conexión".into(),
        }
    }
}
fn connections() -> Result<Network> {
    let mut net = Network::default();
    let list = NetworkInformation::GetConnectionProfiles()?;
    let mut failed = false;
    let mut read = |p: windows::Networking::Connectivity::ConnectionProfile, preferred: bool| {
        let Ok(level) = p.GetNetworkConnectivityLevel() else {
            failed = true;
            return;
        };
        if level == Level::None {
            return;
        }
        let kind = link(&p);
        let bars = if kind == Link::Wifi {
            p.GetSignalBars().and_then(|s| s.Value()).unwrap_or(255)
        } else {
            255
        };
        net.record(kind, level == Level::InternetAccess, bars, preferred);
    };
    for i in 0..list.Size()? {
        if let Ok(p) = list.GetAt(i) {
            read(p, false);
        }
    }
    if let Ok(active) = NetworkInformation::GetInternetConnectionProfile() {
        read(active, true);
    }
    if failed && net.route == Link::Offline {
        return Err(windows::core::Error::from_hresult(windows::core::HRESULT(
            0x80004005u32 as i32,
        )));
    }
    Ok(net)
}
impl Live {
    pub unsafe fn read() -> Self {
        Self {
            sound: read_audio().ok(),
            net: connections().ok(),
        }
    }
    pub fn speaker(&self) -> &'static str {
        match self.sound {
            None => "\u{e783}",
            Some((_, true)) => "\u{e74f}",
            Some((0, _)) => "\u{e992}",
            Some((1..=33, _)) => "\u{e993}",
            Some((34..=66, _)) => "\u{e994}",
            _ => "\u{e995}",
        }
    }
    pub fn volume(&self) -> String {
        match self.sound {
            Some((n, true)) => format!("Silencio · {n}%"),
            Some((n, false)) => format!("Volumen · {n}%"),
            None => "Sin salida".into(),
        }
    }

    pub fn wired(&self) -> bool {
        self.net.is_some_and(|n| n.cable)
    }
    pub fn online(&self) -> bool {
        self.net.is_some_and(|n| n.route != Link::Offline)
    }
    pub fn signal(&self) -> &'static str {
        let Some(n) = self.net else { return "\u{e9ce}" };
        match n.route {
            Link::Ethernet => "\u{e839}",
            Link::Other => "\u{e774}",
            Link::Offline => "\u{eb5e}",
            Link::Wifi => match n.bars {
                Some(0 | 1) => "\u{e872}",
                Some(2) => "\u{e873}",
                Some(3) => "\u{e874}",
                _ => "\u{e701}",
            },
        }
    }
    pub fn network_title(&self) -> String {
        self.net.map_or_else(|| "Red".into(), Network::title)
    }
    pub fn access(&self) -> &'static str {
        match self.net {
            None => "Sin datos",
            Some(n) if n.route == Link::Offline => "Sin internet",
            Some(n) if n.cable && n.bars.is_some() => match n.route {
                Link::Wifi => "Internet por Wi-Fi",
                Link::Ethernet => "Internet por LAN",
                _ => "Con internet",
            },
            _ => "Con internet",
        }
    }
    pub fn network(&self) -> String {
        format!("{} · {}", self.network_title(), self.access())
    }
}
fn level(now: u8, steps: i32) -> u8 {
    (now as i32 + steps * 2).clamp(0, 100) as u8
}
pub fn steps(acc: &mut i32, delta: i32) -> i32 {
    *acc += delta;
    let n = *acc / 120;
    *acc %= 120;
    n
}
pub unsafe fn set_volume(percent: u8) -> Result<(u8, bool)> {
    let dev = output()?;
    dev.SetMasterVolumeLevelScalar(percent.min(100) as f32 / 100., null())?;
    Ok((
        (dev.GetMasterVolumeLevelScalar()? * 100.).round() as u8,
        dev.GetMute()?.as_bool(),
    ))
}
pub unsafe fn adjust(n: i32) -> Result<()> {
    let dev = output()?;
    let now = (dev.GetMasterVolumeLevelScalar()? * 100.).round() as u8;
    let next = level(now, n);
    if next != now {
        dev.SetMasterVolumeLevelScalar(next as f32 / 100., null())?;
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wheel() {
        let mut a = 0;
        assert_eq!(steps(&mut a, 40), 0);
        assert_eq!(steps(&mut a, 80), 1);
        assert_eq!(steps(&mut a, -240), -2);
        assert_eq!(level(50, 1), 52);
        assert_eq!(level(50, -1), 48);
        assert_eq!(level(1, -1), 0);
        assert_eq!(level(99, 1), 100);
    }
    #[test]
    fn icons() {
        let mut l = Live::default();
        l.sound = Some((75, false));
        let ic = l.speaker();
        l.sound = Some((75, true));
        assert_ne!(ic, l.speaker());
        l.net = Some(Network::default());
        let old = l.signal();
        l.net = Some(Network {
            bars: Some(4),
            route: Link::Wifi,
            ..Default::default()
        });
        assert_ne!(old, l.signal());
    }
}

#[test]
fn distinguish_link_and_internet() {
    let mut l = Live::default();
    let mut n = Network::default();
    assert_eq!(l.access(), "Sin datos");
    l.net = Some(n);
    assert_eq!(l.network_title(), "Sin conexión");
    n.record(Link::Ethernet, false, 255, false);
    l.net = Some(n);
    assert_eq!(l.network(), "Ethernet · Sin internet");
    n.record(Link::Ethernet, true, 255, true);
    l.net = Some(n);
    assert_eq!(l.network(), "Ethernet · Con internet");
    assert_eq!(l.signal(), "\u{e839}");
    n.record(Link::Wifi, true, 4, false);
    l.net = Some(n);
    assert_eq!(l.access(), "Internet por LAN");
    n.record(Link::Wifi, true, 4, true);
    l.net = Some(n);
    assert_eq!(l.network(), "Cable + Wi-Fi · Internet por Wi-Fi");
}
