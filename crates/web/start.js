// Chargeur de l'écran, servi en fichier : la CSP refuse le script en ligne que trunk injecte par
// défaut (pattern_script vide dans Trunk.toml). Il lance le module wasm-bindgen et le wasm que
// trunk précharge (noms à empreinte, intégrité SRI).
const glue = document.querySelector('link[rel="modulepreload"]').href;
const wasm = document.querySelector('link[rel="preload"][as="fetch"]').href;
const { default: init } = await import(glue);
await init({ module_or_path: wasm });
