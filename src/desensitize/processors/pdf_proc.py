"""PDF 处理器：PyMuPDF 擦除原名 + 整行重排绘制代号。

排版策略（关键）：
- 以 PDF 的「行(line)」为单位处理。先把整行文本做替换，再整行重绘，
  这样短代号会自然顶掉长名占的宽度，后续文字跟着左移，不会留空洞。
  （旧做法「逐别名擦除 + 原位插入代号」在代号远短于原名时，
  句子里会空出一大块，排版看起来是坏的。）
- 字号、基线沿用原 span（origin 即基线，避免代号上下偏移）。
- 字体分段：中文用 MuPDF 内置 CJK 字体 'china-s'（跨平台无需系统字体
  文件），ASCII 段单独用内置 'helv'。内置 CJK 字体的西文字形是「宽
  advance + 窄字形」，整串画 "AB公司" 会散成 "A B 公司"，与 docx/xlsx
  里紧凑的代号对不上；两者基线相同，混排可自然对齐。
- 整行无命中的行完全不碰，保留原始矢量文字。
- 重排后若超出页宽，回退为「按 span 原位替换」，保证内容不丢。
"""
import pymupdf

from .base import Processor, ProcessError, SkipFile

CJK_FONT = 'china-s'
LATIN_FONT = 'helv'
CENTER_TOL = 20.0    # 行中心与页中心偏差小于该值即视为居中
EDGE_MARGIN = 8.0    # 重排后右边界超出页宽该值则回退

_FONTS = {}


def _font(name):
    """惰性构造内置字体对象（用于文本宽度测算）。"""
    if name not in _FONTS:
        _FONTS[name] = pymupdf.Font(name)
    return _FONTS[name]


def _segments(text):
    """按字符集把文本切成 [(fontname, chunk)]：ASCII 走 helv，其余走 CJK。"""
    segs = []
    for ch in text:
        name = LATIN_FONT if ch.isascii() and ch.isprintable() else CJK_FONT
        if segs and segs[-1][0] == name:
            segs[-1][1] += ch
        else:
            segs.append([name, ch])
    return segs


def _text_width(text, size):
    """按分段字体累加文本宽度（pt）。"""
    if not text:
        return 0.0
    return sum(_font(n).text_length(s, size) for n, s in _segments(text))


def _iter_lines(page):
    """按阅读顺序产出页面上每一行（含表格内文本）。"""
    for block in page.get_text('dict')['blocks']:
        if block.get('type') != 0:
            continue
        for line in block.get('lines', ()):
            if line.get('spans'):
                yield line


class PdfProcessor(Processor):
    extensions = ('.pdf',)

    def process(self, src, dst, engine):
        try:
            doc = pymupdf.open(src)
        except Exception as e:
            raise ProcessError(f'无法解析 pdf: {e}')
        # 扫描件检测：所有页均无可编辑文本
        if all(not page.get_text().strip() for page in doc):
            raise SkipFile('疑似扫描件 PDF（无可编辑文本），跳过')
        hits = 0
        for page in doc:
            hits += self._process_page(page, engine)
        doc.save(dst, garbage=4, deflate=True)
        return {'status': 'ok', 'hits': hits, 'reason': ''}

    # ---- 单页处理：先规划 → 统一擦除 → 逐行重绘 ----
    def _process_page(self, page, engine):
        lines = list(_iter_lines(page))
        if not lines:
            return 0
        # 段落左边界：与它对齐的行一律视为左对齐，避免长行被误判成居中
        left_edge = min(line['bbox'][0] for line in lines)
        plans = []
        for line in lines:
            plan = self._plan(page, line, engine, left_edge)
            if plan:
                plans.append(plan)
        if not plans:
            return 0
        for plan in plans:
            for span in plan['spans']:
                page.add_redact_annot(pymupdf.Rect(span['bbox']))
        page.apply_redactions(images=pymupdf.PDF_REDACT_IMAGE_NONE)
        for plan in plans:
            self._draw(page, plan)
        return sum(plan['hits'] for plan in plans)

    def _plan(self, page, line, engine, left_edge):
        """为一个有命中的行生成重绘方案；无命中返回 None。"""
        spans = sorted((s for s in line['spans'] if s.get('text')),
                       key=lambda s: s['bbox'][0])
        if not spans:
            return None
        texts = [engine.apply(s['text']) for s in spans]
        if all(t == s['text'] for t, s in zip(texts, spans)):
            return None
        items, prev_right = [], None
        for span, text in zip(spans, texts):
            gap = 0.0 if prev_right is None else max(0.0,
                                                     span['bbox'][0] - prev_right)
            items.append({'span': span, 'text': text, 'gap': gap,
                          'width': _text_width(text, span['size'])})
            prev_right = span['bbox'][2]
        width = sum(it['gap'] + it['width'] for it in items)
        start = self._start_x(page, line['bbox'], width, left_edge)
        return {
            'spans': spans,
            'items': items,
            'start_x': start,
            'hits': sum(engine.hit_count(s['text']) for s in spans),
            'overflow': start + width > page.rect.width - EDGE_MARGIN,
        }

    @staticmethod
    def _start_x(page, bbox, width, left_edge):
        """居中行保持居中，其余沿用原左边界。"""
        centered = (bbox[0] > left_edge + CENTER_TOL
                    and abs(bbox[0] - (page.rect.width - bbox[2])) < CENTER_TOL)
        if centered:
            return max(0.0, page.rect.width / 2 - width / 2)
        return bbox[0]

    def _draw(self, page, plan):
        """按方案逐段插入文本；溢出时退回各 span 的原始横向位置。"""
        x = plan['start_x']
        for item in plan['items']:
            span = item['span']
            if plan['overflow']:
                self._write(page, span['bbox'][0], span, item['text'])
            else:
                x += item['gap']
                x += self._write(page, x, span, item['text'])

    @staticmethod
    def _write(page, x, span, text):
        """在 span 原位分段插入文本，返回实际推进的宽度。"""
        if not text:
            return 0.0
        size = span['size']
        origin = span.get('origin') or (span['bbox'][0], span['bbox'][3])
        color = pymupdf.sRGB_to_pdf(span.get('color', 0))
        end = x
        for name, chunk in _segments(text):
            try:
                page.insert_text((end, origin[1]), chunk, fontname=name,
                                 fontsize=size, color=color)
            except Exception:
                pass
            end += _font(name).text_length(chunk, size)
        return end - x