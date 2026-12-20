#include "ScreenShare.h"
#include <AK/JsonArray.h>
#include <AK/JsonValue.h>
#include <AK/StringBuilder.h>
#include <LibCore/EventLoop.h>
#include <LibWebCommon/WebDriver/BiDi.h>
#include <LibWebView/WebContentClient.h>

namespace Tetron::ScreenShare {

// Runs in each document before the page's own scripts, so that a page that
// looks for getDisplayMedia() while it loads finds it. Not in frames, and not
// in a page without https, which has no mediaDevices either.
//
// The call asks the browser through prompt(), which answers at once; the user
// is asked after that, and settle() ends the wait. A page could call that
// prompt() itself: it would only bring up the same question to the user.
static constexpr StringView page_script = R"~~~(()=>{
const w=window;if(w!==w.top||!w.isSecureContext||!w.MediaDevices||'getDisplayMedia' in w.MediaDevices.prototype)return;
const ask=w.prompt.bind(w),active=w.navigator.userActivation;let waiting=null;
const refuse=(n,m)=>Promise.reject(new DOMException(m,n));
const media={getDisplayMedia(options={}){
if(options&&options.video===false)return Promise.reject(new TypeError('video is required'));
if(active&&!active.isActive)return refuse('InvalidStateError','getDisplayMedia needs a click or a key');
if(waiting)return refuse('InvalidStateError','getDisplayMedia is already asking');
if(ask('\u0001tetron-screen')!=='ok')return refuse('NotAllowedError','Permission denied');
return new Promise((resolve,reject)=>{waiting={resolve,reject}})}};
Object.defineProperty(w.MediaDevices.prototype,'getDisplayMedia',{value:media.getDisplayMedia,writable:true,enumerable:true,configurable:true});
Object.defineProperty(w,'__tetronScreen',{value:{
settle(stream,message){const p=waiting;waiting=null;if(p)stream?p.resolve(stream):p.reject(new DOMException(message,'NotAllowedError'));return !!p}}});
})~~~"sv;

// Draws pictures of the whole screen, or the cells of tetron-wm, on a canvas of the page and gives the page the canvas as a
// video. The drawing functions are those of the page casttui shows on a
// Chromecast (~/code/casttui, cells_page.py); the protocol, with the pictures
// that tetron-wm adds for a share, is described in tetron-wm's src/share.rs.
//
// Pictures of tetron-wm lie on two more canvases, one under the cells (the
// wallpaper) and one over them; a cell is put together from its part of each.
static constexpr StringView painter_script = R"~~~((S=>{if(S.push)return;
let cv,ctx,cols=0,rows=0,cw=0,ch=0,ox=0,oy=0,grid=[],cur=null,dirty=new Set(),tracks=null;
// The background that lets the wallpaper through (tetron-wm's TERM_BG).
const THROUGH=0x030104FF;
let under=null,over=null,covered=new Set(),list=[],bitmaps=new Map();
const FONT = '"DejaVu Sans Mono","Noto Sans Mono","Roboto Mono",monospace';
const hex = v => { const a = v >>> 0; return [a >>> 24, (a >>> 16) & 255, (a >>> 8) & 255, a & 255]; };
const css = v => { const [r, g, b, a] = hex(v); return a ? "rgb(" + r + "," + g + "," + b + ")" : "#000"; };

function setCell(x, y, bg, fg, at, c) { grid[y * cols + x] = [bg, fg, at, c]; dirty.add(y * cols + x); }

function blockRects(code, x, y) {
  // Quadrant bits: 1 UL, 2 UR, 4 LL, 8 LR. Returns [x0, y0, x1, y1] in cell fractions.
  const q = { 0x2596: 4, 0x2597: 8, 0x2598: 1, 0x2599: 1 | 4 | 8, 0x259A: 1 | 8, 0x259B: 1 | 2 | 4, 0x259C: 1 | 2 | 8, 0x259D: 2, 0x259E: 2 | 4, 0x259F: 2 | 4 | 8 };
  const r = [];
  if (code === 0x2580) r.push([0, 0, 1, .5]);
  else if (code >= 0x2581 && code <= 0x2588) r.push([0, 1 - (code - 0x2580) / 8, 1, 1]);
  else if (code >= 0x2589 && code <= 0x258F) r.push([0, 0, (0x2590 - code) / 8, 1]);
  else if (code === 0x2590) r.push([.5, 0, 1, 1]);
  else if (code === 0x2594) r.push([0, 0, 1, 1 / 8]);
  else if (code === 0x2595) r.push([7 / 8, 0, 1, 1]);
  else if (q[code]) { const m = q[code]; if (m & 1) r.push([0, 0, .5, .5]); if (m & 2) r.push([.5, 0, 1, .5]); if (m & 4) r.push([0, .5, .5, 1]); if (m & 8) r.push([.5, .5, 1, 1]); }
  else return null;
  return r;
}

function boxLines(code) {
  // Light(1)/heavy(2)/double(3) segments as [left, right, up, down] weights for common glyphs.
  const t = {
    0x2500: [1, 1, 0, 0], 0x2501: [2, 2, 0, 0], 0x2502: [0, 0, 1, 1], 0x2503: [0, 0, 2, 2],
    0x250C: [0, 1, 0, 1], 0x2510: [1, 0, 0, 1], 0x2514: [0, 1, 1, 0], 0x2518: [1, 0, 1, 0],
    0x251C: [0, 1, 1, 1], 0x2524: [1, 0, 1, 1], 0x252C: [1, 1, 0, 1], 0x2534: [1, 1, 1, 0], 0x253C: [1, 1, 1, 1],
    0x2550: [3, 3, 0, 0], 0x2551: [0, 0, 3, 3], 0x2554: [0, 3, 0, 3], 0x2557: [3, 0, 0, 3], 0x255A: [0, 3, 3, 0], 0x255D: [3, 0, 3, 0],
    0x2560: [0, 3, 3, 3], 0x2563: [3, 0, 3, 3], 0x2566: [3, 3, 0, 3], 0x2569: [3, 3, 3, 0], 0x256C: [3, 3, 3, 3],
    0x256D: [0, 1, 0, 1], 0x256E: [1, 0, 0, 1], 0x256F: [1, 0, 1, 0], 0x2570: [0, 1, 1, 0]
  };
  return t[code] || null;
}

function paint(x, y) {
  const g = grid[y * cols + x]; if (!g) return;
  let [bg, fg, at, c] = g;
  if (at & 8) { const t = bg; bg = fg; fg = t; }
  const px = ox + x * cw, py = oy + y * ch;
  if (bg >>> 0 === THROUGH) { ctx.fillStyle = "#000"; ctx.fillRect(px, py, cw, ch); if (under) ctx.drawImage(under.canvas, px, py, cw, ch, px, py, cw, ch); }
  else { ctx.fillStyle = css(bg); ctx.fillRect(px, py, cw, ch); }
  paintGlyph(px, py, fg, at, c);
  if (cur && cur.x === x && cur.y === y) { ctx.fillStyle = css(fg); ctx.fillRect(px, py, cw, ch); paintGlyph(px, py, bg, at, c); }
  if (over && covered.has(y * cols + x)) ctx.drawImage(over.canvas, px, py, cw, ch, px, py, cw, ch);
}

function paintGlyph(px, py, fg, at, c) {
  if (c === " " || !c) return;
  const code = c.codePointAt(0);
  ctx.fillStyle = css(fg); ctx.strokeStyle = css(fg);
  const rects = (code >= 0x2580 && code <= 0x259F) ? blockRects(code) : null;
  if (rects) {
    for (const [a, b, e, d] of rects) { const x0 = px + Math.round(a * cw), x1 = px + Math.round(e * cw), y0 = py + Math.round(b * ch), y1 = py + Math.round(d * ch); ctx.fillRect(x0, y0, x1 - x0, y1 - y0); }
    if (code >= 0x2591 && code <= 0x2593) { ctx.globalAlpha = (code - 0x2590) / 4; ctx.fillRect(px, py, cw, ch); ctx.globalAlpha = 1; }
    return;
  }
  const bl = (code >= 0x2500 && code <= 0x257F) ? boxLines(code) : null;
  if (bl) {
    const mx = px + Math.floor(cw / 2), my = py + Math.floor(ch / 2), th = Math.max(1, Math.round(cw / 8));
    const seg = (w, x0, y0, x1, y1, horiz) => {
      if (!w) return;
      const t = w === 2 ? th * 2 : th;
      if (w === 3) { const o = th * 1.5; const a = horiz ? [[x0, y0 - o, x1, y0 - o + th], [x0, y0 + o - th, x1, y0 + o]] : [[x0 - o, y0, x0 - o + th, y1], [x0 + o - th, y0, x0 + o, y1]]; for (const r of a) ctx.fillRect(r[0], r[1], r[2] - r[0], r[3] - r[1]); }
      else if (horiz) ctx.fillRect(x0, y0 - (t >> 1), x1 - x0, t); else ctx.fillRect(x0 - (t >> 1), y0, t, y1 - y0);
    };
    const [l, r, u, d] = bl;
    seg(l, px, my, mx + th, my, true); seg(r, mx - th, my, px + cw, my, true);
    seg(u, mx, py, mx, my + th, false); seg(d, mx, my - th, mx, py + ch, false);
    return;
  }
  ctx.font = (at & 2 ? "italic " : "") + (at & 1 ? "bold " : "") + Math.floor(ch * 0.8) + "px " + FONT;
  ctx.textBaseline = "alphabetic";
  ctx.fillText(c, px, py + Math.floor(ch * 0.78), cw);
  if (at & 4) ctx.fillRect(px, py + ch - Math.max(1, Math.round(ch / 14)), cw, Math.max(1, Math.round(ch / 14)));
}


const flush=()=>{for(const i of dirty)paint(i%cols,(i/cols)|0);const drawn=dirty.size>0;dirty.clear();if(drawn)ready()};
const cellsOf=(p,f)=>{const [,x,y,w,h]=p;for(let j=Math.max(0,y);j<Math.min(rows,y+h);j++)for(let i=Math.max(0,x);i<Math.min(cols,x+w);i++)f(j*cols+i)};
const surface=()=>{const c=document.createElement('canvas');c.width=cv.width;c.height=cv.height;return c.getContext('2d')};
// One picture onto its canvas, if it is decoded: else it is drawn when it is.
const put=p=>{const b=bitmaps.get(p[0]);if(!b)return;const [,x,y,w,h,src,z]=p,l=z<0?(under||=surface()):(over||=surface());
const to=[x*cw,y*ch,w*cw,h*ch];if(z>=0)l.clearRect(...to);
src?l.drawImage(b,...src,...to):l.drawImage(b,...to);cellsOf(p,i=>dirty.add(i))};
const where=p=>p.slice(1).join();
const place=next=>{const old=list;list=next;
// A video: the same places with new pictures, the old ones stay until then.
if(next.length===old.length&&next.every((p,i)=>where(p)===where(old[i])))next.forEach((p,i)=>{if(p[0]!==old[i][0])put(p)});
else{for(const l of [under,over])if(l)l.clearRect(0,0,cv.width,cv.height);
for(const p of old)cellsOf(p,i=>dirty.add(i));covered=new Set();for(const p of next){if(p[6]>=0)cellsOf(p,i=>covered.add(i));cellsOf(p,i=>dirty.add(i));put(p)}}
const used=new Set(next.map(p=>p[0]));for(const [id,b] of bitmaps)if(!used.has(id)){if(b)b.close();bitmaps.delete(id)}};
// null while it is decoded. One that came too late for its list is dropped.
const image=async m=>{bitmaps.set(m.id,null);let b=null;try{b=await createImageBitmap(blob(m.png,'image/png'))}catch(e){return}
if(!S.push||bitmaps.get(m.id)!==null){b.close();return}
bitmaps.set(m.id,b);for(const p of list)if(p[0]===m.id)put(p);flush()};
const begin=m=>{for(const b of bitmaps.values())if(b)b.close();bitmaps=new Map();list=[];under=over=null;covered=new Set();
cols=m.cols;rows=m.rows;grid=new Array(cols*rows);cur=null;dirty.clear();
// Whole cells, about as tall as 1080 lines; even sizes, as video needs.
cw=Math.max(6,Math.floor(Math.min(1920/cols,1080/(rows*2))));ch=cw*2;
if(!cv){cv=document.createElement('canvas');ctx=cv.getContext('2d',{alpha:false})}
cv.width=cols*cw+(cols*cw&1);cv.height=rows*ch;ctx.fillStyle='#000';ctx.fillRect(0,0,cv.width,cv.height)};
const spans=list=>{for(const [x,y,fg,bg,at,text] of list){let i=0;for(const c of text){if(x+i<cols&&y<rows)setCell(x+i,y,bg,fg,at,c);i++}}};
const cursor=n=>{if(cur)dirty.add(cur.y*cols+cur.x);cur=n;if(cur)dirty.add(cur.y*cols+cur.x)};
// Pages ask a track what it shows, and stop it, or a copy of it, when done.
const own=t=>{const settings=t.getSettings.bind(t),clone=t.clone.bind(t);
t.getSettings=()=>({...settings(),width:cv.width,height:cv.height,displaySurface:'monitor',logicalSurface:true,cursor:'always'});
t.clone=()=>own(clone());tracks.push(t);return t};
// The canvas has its first picture: the page gets its video.
const ready=()=>{if(tracks)return;tracks=[];const stream=cv.captureStream(15);stream.getTracks().forEach(own);if(!S.settle(stream))tracks.forEach(t=>t.stop())};
// Pictures are decoded one at a time; of those that come meanwhile the newest counts.
let next=null,busy=false;
const blob=(data,type)=>{const b=atob(data),u=new Uint8Array(b.length);for(let i=0;i<b.length;i++)u[i]=b.charCodeAt(i);return new Blob([u],{type})};
const picture=async data=>{next=data;if(busy)return;busy=true;try{while(next){const b=blob(next,'image/jpeg');next=null;
const p=await createImageBitmap(b);if(!S.push){p.close();break}
if(!cv){cv=document.createElement('canvas');ctx=cv.getContext('2d',{alpha:false})}
if(cv.width!==p.width||cv.height!==p.height){cv.width=p.width;cv.height=p.height}
ctx.drawImage(p,0,0);p.close();ready()}}catch(e){S.settle(null,'The picture of the screen can not be read')}busy=false};
S.push=lines=>{for(const line of lines){const m=JSON.parse(line);
if(m.t==='jpeg'){picture(m.data);continue}
if(m.t==='hello')begin(m);else if(!cols)continue;
else if(m.t==='image')image(m);
else if(m.t==='place')place(m.list);
else if(m.t==='full'||m.t==='diff')spans(m.spans);
else if(m.t==='cursor')cursor(m.x==null?null:{x:m.x,y:m.y});}
// At once, not in an animation frame: a tab in the background has none.
flush();
return !tracks||tracks.some(t=>t.readyState==='live')?1:0};
// Ended from outside: the page is told, as it is when a user stops sharing.
S.end=()=>{for(const t of tracks||[])if(t.readyState==='live'){t.stop();t.dispatchEvent(new Event('ended'))}
S.settle(null,'Sharing ended');tracks=null;cv=null;cols=0;grid=[];delete S.push;delete S.end};
})(window.__tetronScreen))~~~"sv;

void install_in_page_processes()
{
    // The process is launched after this returns: it is there in the next turn
    // of the event loop, before a page has come from the network.
    // The engine runs such scripts for WebDriver. The rest of the WebDriver
    // state stays off, so pages see no automated browser.
    Core::deferred_invoke([] {
        WebView::WebContentClient::for_each_client([](WebView::WebContentClient& client) {
            Web::WebDriver::BiDiSessionState state;
            state.preload_scripts.append({
                .id = "tetron-screen"_string,
                .function_declaration = MUST(String::from_utf8(page_script)),
                .arguments = JsonArray {},
                .contexts = {},
                .sandbox = {},
                .user_contexts = {},
            });
            client.async_set_webdriver_bidi_session_state(move(state));
            return IterationDecision::Continue;
        });
    });
}

String refuse(StringView reason)
{
    return MUST(String::formatted("window.__tetronScreen&&__tetronScreen.settle(null,{})", JsonValue { reason }.serialized()));
}

// The lines go in as strings: what is in them is never run.
String push(ReadonlySpan<ByteString> lines)
{
    JsonArray array;
    for (auto const& line : lines)
        array.must_append(JsonValue { line.view() });
    StringBuilder script;
    script.append("(()=>{if(!window.__tetronScreen)return '\\u0001tetron-screen-state\\n0';"sv);
    script.append(painter_script);
    script.append(";return '\\u0001tetron-screen-state\\n'+__tetronScreen.push("sv);
    script.append(array.serialized());
    script.append(")})()"sv);
    return MUST(script.to_string());
}

String end()
{
    return "window.__tetronScreen&&__tetronScreen.end&&__tetronScreen.end()"_string;
}

}
