// Stub viewer used when web/dist is absent. Shows which server the shell attached to.
(function () {
  const server = new URLSearchParams(location.search).get("server") || "(none)";
  document.getElementById("server").textContent = server;
  document.documentElement.dataset.stub = "1";
})();
