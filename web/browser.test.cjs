// Convidado pelo Chrome contra o app, só neste PC.
// node web/browser.test.cjs <teste.exe> [pasta para fotos]   (requer playwright-core)
const { chromium } = require('playwright-core');
const { spawn } = require('node:child_process');
const assert = require('node:assert/strict');
const [exe, shots] = process.argv.slice(2);
const host = spawn(exe, ['--nocapture', '--ignored', 'browser_guest'], { windowsHide: true });
let out = '', browser;
host.stdout.on('data', d => { out += d; });
host.stderr.on('data', d => { out += d; });
const done = new Promise(r => host.once('exit', r));

async function link() {
  for (let i = 0; i < 100; i++) {
    const m = out.match(/LINK (\S+)/);
    if (m) return m[1];
    await new Promise(r => setTimeout(r, 100));
  }
  throw new Error('a sala não abriu');
}

(async () => {
  const url = await link();
  browser = await chromium.launch({ channel: 'chrome', headless: true });
  const p = await browser.newPage({ viewport: { width: 1280, height: 760 } });
  p.setDefaultTimeout(10000);
  const errors = [];
  p.on('pageerror', e => errors.push(e.message));
  p.on('console', m => { if (m.type() === 'error') errors.push(m.text()); });
  await p.addInitScript(() => {
    if (!navigator.mediaDevices) return;
    navigator.mediaDevices.getDisplayMedia = async () => {
      const c = Object.assign(document.createElement('canvas'), { width: 1280, height: 720 });
      const x = c.getContext('2d');
      let t = 0;
      setInterval(() => {
        x.fillStyle = `hsl(${t++ % 360} 60% 40%)`; x.fillRect(0, 0, 1280, 720);
        x.fillStyle = 'white'; x.font = '80px Arial'; x.fillText('Chrome ' + t, 100, 200);
      }, 16);
      return c.captureStream(60);
    };
  });
  const photo = n => shots && p.screenshot({ path: `${shots}/web-${n}.png` });
  await p.goto(url);
  assert(!p.url().includes('#'), 'a chave ficou na barra de endereço');
  await photo('home');
  await p.fill('#name', 'Nico');
  await p.fill('#pass', 'errada');
  await p.click('#enter');
  await p.getByText('Senha errada').waitFor();
  await p.fill('#pass', 'segredo');
  await p.click('#enter');
  await p.locator('#room').waitFor();
  await p.locator('#grid canvas').waitFor();
  await p.click('#talk');
  await p.fill('#msg', 'oi <b>daqui</b>');
  await p.press('#msg', 'Enter');
  await p.getByText('oi <b>daqui</b>').waitFor();
  await p.waitForTimeout(2500);
  await p.mouse.move(300, 300);
  await p.click('#nerdy');
  await p.waitForTimeout(2200);
  const stats = await p.textContent('#stats');
  await photo('room');
  await p.mouse.move(400, 300);  // a barra some com o mouse parado
  await p.mouse.move(420, 320);
  await p.click('#share');
  for (let i = 0; i < 100 && !out.includes('DO NAVEGADOR'); i++) await p.waitForTimeout(100);
  await p.locator('#grid video').waitFor();
  assert.equal(await p.locator('.tile').count(), 2, 'a própria tela e a do outro');
  await p.waitForTimeout(600);
  await photo('sharing');
  await p.mouse.move(400, 300);
  await p.click('#leave');
  await p.locator('#home').waitFor();
  console.log('no navegador:', stats);
  assert(parseInt(stats) > 20, stats);
  assert.deepEqual(errors, []);
  assert.equal(await done, 0, out);
  console.log(out.match(/DO NAVEGADOR.*/)[0]);
})().catch(e => { console.error(e, out); process.exitCode = 1; host.kill(); })
  .finally(() => browser?.close());
