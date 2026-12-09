async function startConsole() {
  try {
    const consoleWasm = await import("./wasm/guyu_console.js");
    await consoleWasm.default();
    consoleWasm.start(window.matchMedia("(prefers-color-scheme: dark)").matches);
  } catch (error) {
    const status = document.getElementById("loading");
    if (status) status.textContent = "Guyu 控制台启动失败，请刷新页面重试。";
    console.error("Guyu console startup failed", error);
  }
}

startConsole();
