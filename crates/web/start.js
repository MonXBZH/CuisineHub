// Chargeur de l'écran, servi en fichier : la CSP refuse le script en ligne que trunk injecte par
// défaut (pattern_script vide dans Trunk.toml). Il lance le module wasm-bindgen et le wasm que
// trunk précharge (noms à empreinte, intégrité SRI) ; check-dist.sh vérifie ces deux liens.
const GLUE = 'link[rel="modulepreload"][href*="/cuisine-web-"][href$=".js"]';
const WASM = 'link[rel="preload"][href*="/cuisine-web-"][href$="_bg.wasm"]';

try {
  const glue = document.querySelector(GLUE);
  const wasm = document.querySelector(WASM);
  if (!glue || !wasm) throw new Error("préchargements de l'écran introuvables");
  const { default: init } = await import(glue.href);
  await init({ module_or_path: wasm.href });
} catch (err) {
  console.error("démarrage de l'écran impossible", err);
  const alert = document.createElement("p");
  alert.className = "start-error";
  alert.setAttribute("role", "alert");
  alert.textContent = "L'écran n'a pas pu démarrer. Recharge la page ; si ça continue, le serveur ne répond pas.";
  document.body.replaceChildren(alert);
}
