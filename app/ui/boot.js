// The first module of the page (#1053). The interface strings are JSON files,
// and the modules of the interface ask for strings while they load, so the
// catalogues have to be there first. Not a top-level await in `i18n.js`:
// macOS 11 knows none before Safari 15, and WebKit has had errors in the order
// of modules that wait for one.
import { loadCatalogues } from "./js/i18n.js";

loadCatalogues().then(() => import("./app.js"));
