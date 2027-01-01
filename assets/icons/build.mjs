// Run with Node.js, Inkscape and ImageMagick 7 only when changing icons.
// Ship the generated files so Rust builds need no graphics toolchain.
import { tmpdir } from "node:os";
import { join } from "node:path";
import { readFileSync, writeFileSync, mkdtempSync, rmSync } from "node:fs";
import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";
process.chdir(fileURLToPath(new URL(".", import.meta.url)));
const svg = name => readFileSync(name + ".svg", "utf8").trim();
const shape = name => svg(name).replace(/^<svg[^>]*>|<\/svg>$/g, "");
const globe = shape("globe_24_color");
const swap = shape("arrow_swap_16_filled");
const brand = small => `<svg xmlns="http://www.w3.org/2000/svg" width="256" height="256" viewBox="0 0 32 32">
  <title>Gateway Switch</title>
  <defs>
    <linearGradient id="badge" x1="0" y1="0" x2=".6" y2="1">
      <stop stop-color="#5088ff"/><stop offset=".53" stop-color="#4054df"/><stop offset="1" stop-color="#5532c2"/>
    </linearGradient>
    <linearGradient id="shine" x2="0" y2="1"><stop stop-color="#b4f4ff" stop-opacity=".68"/><stop offset=".6" stop-color="#92a2ff" stop-opacity="0"/></linearGradient>
  </defs>
  <g transform="translate(-1.6 -1.6) scale(1.3)">${globe}</g>
  <g transform="${small ? 'translate(-2 -2) scale(1.064)' : 'translate(0 0)'}">
    <rect x="11" y="14" width="20" height="17" rx="4.8" fill="url(#badge)"/>
    <rect x="11.25" y="14.25" width="19.5" height="16.5" rx="4.55" fill="none" stroke="url(#shine)" stroke-width=".5"/>
    <g transform="translate(9.8 14.5) scale(1.4 1)" fill="white" stroke="white" stroke-width="${small ? '.58' : '.24'}" stroke-linejoin="round">${swap}</g>
  </g>
</svg>`;
const render = (art, size, format) => {
  const tmp = mkdtempSync(join(tmpdir(), "gateway-icon-"));
  const input = join(tmp, "icon.svg"), output = join(tmp,"icon.png");
  let png;
  try {
    writeFileSync(input, art);
    execFileSync("inkscape", [input, "-w", String(size), "--export-filename="+output]);
    png = readFileSync(output);
  } finally {
    rmSync(tmp,{recursive:true,force:true});
  }
  const options = format==="gray:-" ? ["-alpha","extract"] : [];
  return execFileSync("magick", ["png:-", ...options, "-strip","-depth","8",format], {input:png});
};
writeFileSync("gateway.svg", brand(false)+"\n");
const sizes=[16,20,24,28,32,36,40,48,56,60,64,72,80,96,128,256];
const dir=Buffer.alloc(6+16*sizes.length);
dir.writeUInt16LE(1,2);
dir.writeUInt16LE(sizes.length,4);
let offset=dir.length;
const frames=sizes.map((size,i)=>{
  const frame=render(brand(size<=20),size,"png32:-");
  const pos=6+16*i;
  dir[pos]=dir[pos+1]=size%256;
  dir.writeUInt16LE(1,pos+4);
  dir.writeUInt16LE(32,pos+6);
  dir.writeUInt32LE(frame.length,pos+8);
  dir.writeUInt32LE(offset,pos+12);
  offset+=frame.length;
  return frame;
});
writeFileSync("../../gateway.ico",Buffer.concat([dir,...frames]));
const banner = "../readme/gateway.svg";
const marker = /    <g (?:id="brand"|transform="translate\(57 54\)")[\s\S]*?\n      <text x="132"/;
const mark = '    <g id="brand" transform="translate(54 51) scale(1.9)">'+shape("gateway")+'</g>\n      <text x="132"';
writeFileSync(banner,readFileSync(banner,"utf8").replace(marker,mark));

// One byte of coverage per pixel, arranged by size and then by action ID.
// Paint tints these monochrome masks without loading an SVG engine or fonts.
const glyphs = ["arrow_swap","globe","settings","pulse","arrow_clockwise","arrow_exit","shield_checkmark","router","info","arrow_up_right","star"];
const masks=[];
for (const px of [20,25,30,35,40,50,60]) {
  const artwork=glyphs.map((name,index)=>{
    const refresh=name==="arrow_clockwise";
    const size=refresh?20:24;
    const style = refresh || name === "star" ? "filled" : "regular";
    const source=shape(name+"_"+size+"_"+style);
    return `<g transform="translate(0 ${index*px}) scale(${px/size})">${source}</g>`;
  }).join("");
  const pixels=render(`<svg xmlns="http://www.w3.org/2000/svg" width="${px}" height="${px*glyphs.length}">${artwork}</svg>`,px,"gray:-");
  if(pixels.length!==px*px*glyphs.length) throw Error("Unexpected mask dimensions");
  masks.push(pixels);
}
writeFileSync("glyphs.a8",Buffer.concat(masks));
