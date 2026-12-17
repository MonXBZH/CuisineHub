//! Liaisons navigateur du scanner : `BarcodeDetector` (déclaré ici, sans le drapeau
//! `web_sys_unstable_apis` ni JS écrit à la main), caméra arrière, vibration, visibilité.

use js_sys::{Array, Object, Reflect};
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;
use web_sys::{HtmlVideoElement, MediaStream, MediaStreamConstraints, MediaStreamTrack};

/// Formats lus : ceux des articles d'épicerie.
const FORMATS: [&str; 4] = ["ean_13", "ean_8", "upc_a", "upc_e"];
/// Vibration d'un code accepté (ms).
const VIBRATION_MS: u32 = 80;

#[wasm_bindgen]
extern "C" {
    /// `BarcodeDetector` du navigateur.
    #[wasm_bindgen(js_name = BarcodeDetector)]
    #[derive(Clone)]
    pub type Detector;

    #[wasm_bindgen(constructor, js_class = "BarcodeDetector", catch)]
    fn new(options: &JsValue) -> Result<Detector, JsValue>;

    #[wasm_bindgen(method, js_class = "BarcodeDetector")]
    fn detect(this: &Detector, source: &HtmlVideoElement) -> js_sys::Promise;
}

/// Vrai si le navigateur connaît `BarcodeDetector`.
pub fn detector_available() -> bool {
    Reflect::has(&leptos::prelude::window(), &"BarcodeDetector".into()).unwrap_or(false)
}

/// Détecteur limité aux formats d'épicerie.
pub fn detector() -> Result<Detector, JsValue> {
    let options = Object::new();
    let formats: Array = FORMATS.iter().map(|f| JsValue::from_str(f)).collect();
    Reflect::set(&options, &"formats".into(), &formats)?;
    Detector::new(&options)
}

/// Lectures de l'image courante : (`rawValue`, `format`) ; rien si la détection échoue.
pub async fn detect(detector: &Detector, video: &HtmlVideoElement) -> Vec<(String, String)> {
    let Ok(found) = JsFuture::from(detector.detect(video)).await else {
        return Vec::new();
    };
    Array::from(&found)
        .iter()
        .filter_map(|barcode| {
            let field = |name: &str| Reflect::get(&barcode, &name.into()).ok()?.as_string();
            Some((field("rawValue")?, field("format")?))
        })
        .collect()
}

/// Flux de la caméra arrière, sans son.
pub async fn open() -> Result<MediaStream, JsValue> {
    let video = Object::new();
    Reflect::set(&video, &"facingMode".into(), &"environment".into())?;
    let constraints = MediaStreamConstraints::new();
    constraints.set_video(&video);
    constraints.set_audio_bool(false);
    let promise = leptos::prelude::window()
        .navigator()
        .media_devices()?
        .get_user_media_with_constraints(&constraints)?;
    JsFuture::from(promise).await?.dyn_into()
}

/// Branche le flux sur la vidéo et la lance (muette : la lecture automatique est permise).
pub fn show(video: &HtmlVideoElement, stream: &MediaStream) {
    video.set_muted(true);
    video.set_src_object(Some(stream));
    // La promesse de `play` est ignorée : un refus laisse l'image noire, sans plus.
    let _ = video.play();
}

/// Arrête toutes les pistes : la caméra s'éteint.
pub fn stop(stream: &MediaStream) {
    for track in stream.get_tracks().iter() {
        track.unchecked_into::<MediaStreamTrack>().stop();
    }
}

/// Vibration courte d'un ajout (sans effet là où le téléphone ne vibre pas).
pub fn vibrate() {
    let _ = leptos::prelude::window()
        .navigator()
        .vibrate_with_duration(VIBRATION_MS);
}

/// Vrai si la page est passée en arrière-plan.
pub fn hidden() -> bool {
    leptos::prelude::document().visibility_state() == web_sys::VisibilityState::Hidden
}
