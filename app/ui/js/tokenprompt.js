// Ask for the Discogs token in place (#995).
//
// A Discogs search without a token used to end in a toast that said to enter
// one, and the user had to find Settings for it. This dialog asks for it where
// the search was started, links to the page where Discogs hands tokens out,
// and saves it the way Settings does, into the same #discogs-token field.
import { el, toast } from "./dom.js";
import { invoke } from "./invoke.js";
import { updateSettingsDot } from "./settings.js";

/// Show the prompt. Resolves to the saved token, or "" when it was cancelled.
export function askDiscogsToken() {
  return new Promise((resolve) => {
    const modal = el("token-modal");
    const input = el("token-input");
    const ok = el("token-ok");
    input.value = "";
    ok.disabled = true;
    modal.hidden = false;
    input.focus();

    const done = (token) => {
      modal.hidden = true;
      input.removeEventListener("input", onInput);
      input.removeEventListener("keydown", onKey);
      ok.removeEventListener("click", onOk);
      el("token-cancel").removeEventListener("click", onCancel);
      el("token-get").removeEventListener("click", onGet);
      modal.removeEventListener("click", onBackdrop);
      resolve(token);
    };
    const onInput = () => {
      ok.disabled = !input.value.trim();
    };
    const onOk = async () => {
      const token = input.value.trim();
      if (!token) return;
      try {
        await invoke("save_discogs_token", { token });
      } catch (e) {
        toast(String(e), true);
        return;
      }
      el("discogs-token").value = token;
      updateSettingsDot();
      done(token);
    };
    const onCancel = () => done("");
    const onKey = (e) => {
      if (e.key === "Enter") {
        e.preventDefault();
        onOk();
      } else if (e.key === "Escape") {
        e.preventDefault();
        done("");
      }
    };
    const onGet = () => {
      invoke("open_about_link", { link: "discogsToken" }).catch((e) => toast(String(e), true));
    };
    const onBackdrop = (e) => {
      if (e.target === modal) done("");
    };
    input.addEventListener("input", onInput);
    input.addEventListener("keydown", onKey);
    ok.addEventListener("click", onOk);
    el("token-cancel").addEventListener("click", onCancel);
    el("token-get").addEventListener("click", onGet);
    modal.addEventListener("click", onBackdrop);
  });
}
