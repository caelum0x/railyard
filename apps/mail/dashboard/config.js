// Runtime settings. Plain script (no module) so it can be swapped per deploy
// without touching the app code.
//
//   apiBase  — where the mail-server API lives. "" = same origin (the ServeDir
//              mount in MOUNT.md). For local dev point it at the API, e.g.
//              "http://127.0.0.1:8790"; the dashboard then needs CORS (see MOUNT.md).
//   project  — mail-auth project slug used for magic links (`POST /auth/magic-link`).
//   docsUrl  — link shown in the sidebar footer.
window.MAIL_DASHBOARD = Object.assign(
  {
    apiBase: "",
    project: "dashboard",
    docsUrl: "https://scribase.com/mail/docs",
  },
  window.MAIL_DASHBOARD || {}
);
