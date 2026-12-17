import React from "react";
import ReactDOM from "react-dom/client";
import { initializeLanguage } from "./lib/i18n";
import { App } from "./App";
import "./styles/app.css";

void initializeLanguage().then(() => {
  ReactDOM.createRoot(document.getElementById("root")!).render(
    <React.StrictMode>
      <App />
    </React.StrictMode>,
  );
});
