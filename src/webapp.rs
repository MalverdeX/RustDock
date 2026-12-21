use super::*;
use windows::Win32::UI::Shell::PropertiesSystem::{
    IPropertyStore, SHGetPropertyStoreForWindow, PROPERTYKEY,
};

struct WebApp {
    id: String,
    key: String,
    link: String,
    image: String,
}

fn configured() -> &'static [WebApp] {
    static APPS: std::sync::OnceLock<Vec<WebApp>> = std::sync::OnceLock::new();
    APPS.get_or_init(|| {
        read("brave-webapps.txt")
            .lines()
            .filter_map(|line| {
                let mut fields = line.split('|');
                let id = fields.next()?.trim();
                let link = fields.next()?.trim();
                let image = fields.next()?.trim();
                if !id.starts_with("Brave._crx_") || !link.ends_with(".lnk") {
                    return None;
                }
                Some(WebApp {
                    id: id.into(),
                    key: format!("web:{}", id.to_ascii_lowercase()),
                    link: link.into(),
                    image: image.into(),
                })
            })
            .collect()
    })
}

unsafe fn window_id(h: HWND) -> Option<String> {
    // PKEY_AppUserModel_ID belongs to the top-level window, not its process.
    let store: IPropertyStore =
        SHGetPropertyStoreForWindow(windows::Win32::Foundation::HWND(h)).ok()?;
    let key = PROPERTYKEY {
        fmtid: windows::core::GUID::from_u128(0x9f4c2855_9f79_4b39_a8d0_e1d42de1d5f3),
        pid: 5,
    };
    Some(store.GetValue(&key).ok()?.to_string())
}

fn match_id<'a>(apps: &'a [WebApp], id: Option<&str>) -> Option<&'a WebApp> {
    let id = id?;
    apps.iter().find(|app| app.id == id)
}

pub(super) unsafe fn classify(key: &mut String, path: &mut String, h: HWND) -> bool {
    if key != "brave" || configured().is_empty() {
        return false;
    }
    let Some(app) = match_id(configured(), window_id(h).as_deref()) else {
        return false;
    };
    key.clone_from(&app.key);
    path.clone_from(&app.link);
    true
}

pub(super) fn image<'a>(key: &str, path: &'a str) -> &'a str {
    configured()
        .iter()
        .find(|a| a.key == key)
        .map_or(path, |a| a.image.as_str())
}

#[test]
fn exact_window_identity() {
    let apps = [WebApp {
        id: "Brave._crx_example".into(),
        key: String::new(),
        link: String::new(),
        image: String::new(),
    }];
    assert!(match_id(&apps, Some("Brave._crx_example")).is_some());
    for id in [
        None,
        Some("Brave"),
        Some("Brave._crx_other"),
        Some("Brave._crx_example.Profile2"),
    ] {
        assert!(match_id(&apps, id).is_none());
    }
}

#[test]
fn verify_open_webapp() {
    if std::env::var_os("RUSTDOCK_CHECK_WEBAPP").is_none() {
        return;
    }
    unsafe {
        let hr = CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32);
        let mut v: Vec<(String, String, HWND)> = vec![];
        EnumWindows(Some(collect), &mut v as *mut _ as _);
        let mut normal = 0;
        let mut standalone = 0;
        for (mut key, mut path, h) in v {
            if key != "brave" {
                continue;
            }
            let id = window_id(h);
            if classify(&mut key, &mut path, h) {
                assert_eq!(stem(&path), stem(&configured()[0].link));
                let app = App::resolve(&stem(&path), &path, &key, image(&key, &path), h);
                assert!(usable(&app.raster.src));
                assert_eq!(app.title, stem(&path));
                assert_ne!(app.key, "brave");
                standalone += 1;
            } else if id.as_deref() == Some("Brave") {
                assert_eq!(key, "brave");
                assert_eq!(stem(&path).to_lowercase(), "brave");
                normal += 1;
            }
        }
        println!("normal={normal}, standalone={standalone}");
        assert!(normal > 0 && standalone > 0);
        if hr >= 0 {
            CoUninitialize();
        }
    }
}
