import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { api } from "./api";
import { App } from "./App";
import { fromLocale, type Language } from "./i18n";
import "./styles.css";

async function systemLanguage(): Promise<Language> {
  try {
    return fromLocale((await api.systemInfo()).language);
  } catch {
    return fromLocale(navigator.language);
  }
}

const root = document.getElementById("root");
if (root) {
  void systemLanguage().then((language) =>
    createRoot(root).render(
      <StrictMode>
        <App systemLanguage={language} />
      </StrictMode>,
    ),
  );
}
