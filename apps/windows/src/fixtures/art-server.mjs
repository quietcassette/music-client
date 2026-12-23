// Loopback artwork server for fixture runs: GET /a/<seed>=w<px>-h<px>-... -> JPEG gradient (ffmpeg), cached on disk.
import http from "node:http"; import fs from "node:fs"; import path from "node:path"; import { spawn } from "node:child_process";
const dir = process.argv[2]; fs.mkdirSync(dir, { recursive: true });
const jobs = new Map();
function make(seed, px, file) {
  if (jobs.has(file)) return jobs.get(file);
  const p = new Promise((res) => { const c = spawn("ffmpeg", ["-loglevel", "error", "-y", "-f", "lavfi", "-i", `gradients=s=${px}x${px}:seed=${seed}:duration=1:speed=0.01:n=4,noise=alls=8:allf=t`, "-frames:v", "1", "-q:v", "4", file], { stdio: "ignore" }); c.on("close", res); });
  jobs.set(file, p); p.finally(() => jobs.delete(file)); return p;
}
http.createServer(async (req, rsp) => {
  const m = /^\/a\/(\d+)=w(\d+)-h\d+/.exec(req.url || ""); if (!m) { rsp.writeHead(404).end(); return; }
  const px = Math.min(1200, Math.max(16, +m[2])); const file = path.join(dir, `${m[1]}_${px}.jpg`);
  if (!fs.existsSync(file)) await make(+m[1], px, file);
  if (!fs.existsSync(file)) { rsp.writeHead(500).end(); return; }
  rsp.writeHead(200, { "Content-Type": "image/jpeg", "Cache-Control": "max-age=3600" }); fs.createReadStream(file).pipe(rsp);
}).listen(8765, "127.0.0.1", () => console.log("art-server up"));
