async function checkHealth() {
    const status = document.getElementById("status");
    try {
        const response = await fetch("/api/health", { cache: "no-store" });
        if (!response.ok) throw new Error("API unavailable");
        const data = await response.json();
        status.textContent = data.status === "ok" ? "Rust server connected successfully" : "Unexpected server status";
    } catch (error) {
        status.textContent = "Server connection failed";
        status.style.color = "#ef4444";
    }
}
checkHealth();
