import { createApp } from "vue";
import App from "./App.vue";
import { installContextMenuGuard } from "./context-menu";
import "./styles.css";

// No native WebView menu anywhere; custom menus and text fields keep
// working (see context-menu.ts).
installContextMenuGuard();

createApp(App).mount("#app");
