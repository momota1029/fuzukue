// Store-only ZIP32. All part names are internal ASCII constants and numbers.
function studyZip(parts) {
  const utf8 = new TextEncoder();
  const result = [], central = [];
  const table = Array.from({length:256},(_,i) => {
    for (let j=0;j<8;j++) i = (i>>>1) ^ (i&1 ? 0xedb88320 : 0);
    return i;
  });
  const u16 = n => [n&255,n>>>8&255];
  const u32 = n => [...u16(n),...u16(n>>>16)];
  let offset = 0;
  for (const [name,body] of parts) {
    const path = utf8.encode(name);
    const bytes = typeof body === 'string' ? utf8.encode(body) : body;
    let crc = -1;
    for (const b of bytes) crc = table[(crc^b)&255] ^ (crc>>>8);
    const info = [20,0,0,0,0,0,0,0,33,0,...u32(~crc),...u32(bytes.length),
      ...u32(bytes.length),...u16(path.length),0,0];
    const header = new Uint8Array([80,75,3,4,...info,...path]);
    result.push(header,bytes);
    central.push(new Uint8Array([80,75,1,2,20,0,...info,0,0,0,0,0,0,0,0,0,0,...u32(offset),...path]));
    offset += bytes.length + header.length;
  }
  const size = central.reduce((sum,p) => sum+p.length,0);
  if (offset+size >= 0xffffffff || central.length >= 65535) throw Error('ZIP32 の上限を超過');
  const count = u16(central.length);
  return new Blob([...result,...central,new Uint8Array([80,75,5,6,0,0,0,0,...count,...count,
    ...u32(size),...u32(offset),0,0])]);
}

function studySlides(pages) {
  'use strict';
  const files = new Map();
  const ns = 'http://schemas.openxmlformats.org/';
  const rel = ns+'officeDocument/2006/relationships';
  const p = 'xmlns:p="'+ns+'presentationml/2006/main" xmlns:a="'+ns+'drawingml/2006/main" xmlns:r="'+rel+'"';
  const type = 'application/vnd.openxmlformats-officedocument.';
  const overrides = [];
  function part(path,kind,body) {
    files.set('ppt/'+path+'.xml',body);
    overrides.push('<Override PartName="/ppt/'+path+'.xml" ContentType="'+type+kind+'+xml"/>');
  }
  function relationships(path,links) {
    files.set(path,'<Relationships xmlns="'+ns+'package/2006/relationships">'+
      links.map(([kind,target],i) => '<Relationship Id="rId'+(i+1)+'" Type="'+rel+'/'+kind+'" Target="'+target+'"/>').join('')+
      '</Relationships>');
  }
  const xml = s => s.replace(/[\x00-\x08\x0b\x0c\x0e-\x1f\ufffe\uffff]/g,'')
    .replaceAll('&','&amp;').replaceAll('<','&lt;').replaceAll('>','&gt;');
  const fill = color => '<a:solidFill><a:srgbClr val="'+color.slice(1)+'"/></a:solidFill>';
  const palette = ['193944','FFFFFF','00695E','EEF2EF','259487','D8963A','5378AC','953E7B','A04F42','435E3A','00695E','953E7B'];
  const colors = ['dk1','lt1','dk2','lt2','accent1','accent2','accent3','accent4','accent5','accent6','hlink','folHlink']
    .map((key,i) => '<a:'+key+'><a:srgbClr val="'+palette[i]+'"/></a:'+key+'>').join('');
  const font = '<a:latin typeface="Arial"/><a:ea typeface="Yu Gothic"/><a:cs typeface="Arial"/>';
  const ph = '<a:solidFill><a:schemeClr val="phClr"/></a:solidFill>';
  const fmt = '<a:fillStyleLst>'+ph.repeat(3)+'</a:fillStyleLst><a:lnStyleLst>'+
    ('<a:ln w="12700">'+ph+'</a:ln>').repeat(3)+'</a:lnStyleLst><a:effectStyleLst>'+
    '<a:effectStyle><a:effectLst/></a:effectStyle>'.repeat(3)+'</a:effectStyleLst><a:bgFillStyleLst>'+ph.repeat(3)+'</a:bgFillStyleLst>';
  part('theme/theme1','theme','<a:theme '+p+' name="Study"><a:themeElements><a:clrScheme name="Study">'+colors+
    '</a:clrScheme><a:fontScheme name="Study"><a:majorFont>'+font+'</a:majorFont><a:minorFont>'+font+
    '</a:minorFont></a:fontScheme><a:fmtScheme name="Study">'+fmt+'</a:fmtScheme></a:themeElements></a:theme>');
  const tree = shapes => '<p:cSld><p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr>'+
    '<p:grpSpPr/>'+shapes+'</p:spTree></p:cSld>';
  const map = '<p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr>';
  part('slideMasters/slideMaster1','presentationml.slideMaster','<p:sldMaster '+p+'>'+tree('')+
    '<p:clrMap bg1="lt1" tx1="dk1" bg2="lt2" tx2="dk2" accent1="accent1" accent2="accent2" accent3="accent3" accent4="accent4" accent5="accent5" accent6="accent6" hlink="hlink" folHlink="folHlink"/>'+
    '<p:sldLayoutIdLst><p:sldLayoutId id="2147483649" r:id="rId1"/></p:sldLayoutIdLst></p:sldMaster>');
  const layout = ['slideLayout','../slideLayouts/slideLayout1.xml'];
  relationships('ppt/slideMasters/_rels/slideMaster1.xml.rels',[layout,['theme','../theme/theme1.xml']]);
  part('slideLayouts/slideLayout1','presentationml.slideLayout','<p:sldLayout '+p+' type="blank" preserve="1">'+tree('')+map+'</p:sldLayout>');
  relationships('ppt/slideLayouts/_rels/slideLayout1.xml.rels',[['slideMaster','../slideMasters/slideMaster1.xml']]);
  const deck = [['slideMaster','slideMasters/slideMaster1.xml']];
  let slideIds = '', imageId = 0;
  const emu = n => Math.round(n*12700);
  function slide(items) {
    const number = deck.length;
    const links = [layout];
    const shapes = items.map((o,i) => {
      const id = '<p:cNvPr id="'+(i+2)+'" name="'+o.type+' '+(i+1)+'"/>';
      const transform = '<a:xfrm><a:off x="'+emu(o.x*9.6)+'" y="'+emu(o.y*5.4)+'"/>'+
        '<a:ext cx="'+emu(o.w*9.6)+'" cy="'+emu(o.h*5.4)+'"/></a:xfrm>';
      const geom = '<a:prstGeom prst="'+(o.type==='arrow'?'rightArrow':'rect')+'"><a:avLst/></a:prstGeom>';
      if (o.type === 'image') {
        const name = 'media/image'+(++imageId)+'.png';
        files.set('ppt/'+name,Uint8Array.from(atob(o.src.split(',')[1]),c => c.charCodeAt(0)));
        links.push(['image','../'+name]);
        return '<p:pic><p:nvPicPr>'+id+'<p:cNvPicPr/><p:nvPr/></p:nvPicPr><p:blipFill><a:blip r:embed="rId'+links.length+
          '"/><a:stretch><a:fillRect/></a:stretch></p:blipFill><p:spPr>'+transform+geom+'</p:spPr></p:pic>';
      }
      const text = o.type === 'text';
      let body = '';
      if (text) {
        const align = {left:'l',center:'ctr',right:'r'}[o.align];
        body = '<p:txBody><a:bodyPr wrap="square" lIns="0" tIns="0" rIns="0" bIns="0"><a:normAutofit/></a:bodyPr><a:lstStyle/>'+
          o.text.split(/\r?\n/).map(line => '<a:p><a:pPr algn="'+align+'"><a:buNone/></a:pPr>'+
            '<a:r><a:rPr lang="ja-JP" sz="'+Math.round(o.size*96)+'" b="'+(o.bold?1:0)+'">'+fill(o.color)+font+
            '</a:rPr><a:t>'+xml(line)+'</a:t></a:r></a:p>').join('')+'</p:txBody>';
      }
      return '<p:sp><p:nvSpPr>'+id+'<p:cNvSpPr txBox="'+(text?1:0)+'"/><p:nvPr/></p:nvSpPr><p:spPr>'+
        transform+geom+(text?'<a:noFill/>':fill(o.color))+'<a:ln><a:noFill/></a:ln></p:spPr>'+body+'</p:sp>';
    }).join('');
    const path = 'slides/slide'+number;
    part(path,'presentationml.slide','<p:sld '+p+'>'+tree(shapes)+map+'</p:sld>');
    relationships('ppt/slides/_rels/slide'+number+'.xml.rels',links);
    deck.push(['slide',path+'.xml']);
    slideIds += '<p:sldId id="'+(255+number)+'" r:id="rId'+deck.length+'"/>';
  }
  // Approximate line capacity in full-width characters. Preserve all text,
  // including paragraph breaks, across continuation slides.
  function chunks(text) {
    const result = [];
    let chunk = '',lines = 1,width = 0;
    for (const char of text) {
      width += char.codePointAt(0)<128 ? 0.6 : 1;
      if (char === '\n' || width > 36) {
        width = char === '\n' ? 0 : 1;
        if (++lines>10) { result.push(chunk); chunk = ''; lines = 1; }
      }
      chunk += char;
    }
    return [...result,chunk];
  }
  const label = (text,y,h,size,color,bold=false) => ({
    type:'text',text,x:6,y,w:88,h,size,color,bold,align:'left'
  });
  for (const page of pages) {
    const paragraphs = chunks(page.lecture);
    paragraphs.forEach((body,i) => {
      const counter = paragraphs.length>1 ? '   '+(i+1)+' / '+paragraphs.length : '';
      slide([label(page.chapter+counter,5,5,15,'#00695e',true),
        label(page.title,11,13,30,'#193944',true),
        {type:'rect',color:'#259487',x:6,y:25,w:10,h:0.65},
        label(body,29,59,20,'#193944'),label(page.credit,91,6,12,'#566e73')]);
    });
    if (page.objects.length) slide(page.objects);
  }
  part('presentation','presentationml.presentation.main','<p:presentation '+p+'>'+
    '<p:sldMasterIdLst><p:sldMasterId id="2147483648" r:id="rId1"/></p:sldMasterIdLst>'+
    '<p:sldIdLst>'+slideIds+'</p:sldIdLst><p:sldSz cx="12192000" cy="6858000"/>'+
    '<p:notesSz cx="6858000" cy="9144000"/></p:presentation>');
  relationships('ppt/_rels/presentation.xml.rels',deck);
  relationships('_rels/.rels',[['officeDocument','ppt/presentation.xml']]);
  files.set('[Content_Types].xml','<Types xmlns="'+ns+'package/2006/content-types">'+
    '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'+
    '<Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/>'+
    overrides.join('')+'</Types>');
  return studyZip(files);
}
