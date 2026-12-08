//! Types JSON des requêtes et réponses de l'API `/api/…`, partagés par le serveur
//! (`cuisinehub-server`) et l'écran (`cuisine-web`) : un changement d'API casse la compilation
//! des deux côtés. Serde seulement, aucune logique.

// Types de domaine (quantités, unités) repris par les types JSON à partir de la tâche 2.
use cuisine_core as _;
