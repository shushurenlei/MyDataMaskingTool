"""PDF 处理器：PyMuPDF 擦除原名 + 重排绘制代号。

排版策略（关键）：
- 默认以「行(line)」为单位处理。先把整行文本做替换，再整行重绘，
  这样短代号会自然顶掉长名占的宽度，后续文字跟着左移，不会留空洞。
  （旧做法「逐别名擦除 + 原位插入代号」在代号远短于原名时，
  句子里会空出一大块，排版看起来是坏的。）
- **跨行命中**（长地址被 PDF 换行切断）按行处理拼不起来、会漏替换，
  所以先比较「逐行替换」与「整块替换」的结果：不一致即说明命中跨越
  了行边界，此时改用整块（block）重排，宁可排版略有差异也不能漏。
- 字号、基线沿用原 span（origin 即基线，避免代号上下偏移）。
- 字体分段：中文用 MuPDF 内置 CJK 字体 'china-s'（跨平台无需系统字体
  文件），ASCII 段单独用内置 'helv'。内置 CJK 字体的西文字形是「宽
  advance + 窄字形」，整串画 "AB公司" 会散成 "A B 公司"，与 docx/xlsx
  里紧凑的代号对不上；两者基线相同，混排可自然对齐。
- 处理完还要复查一遍：用 search_for 反查长别名是否仍有残留（它支持
  跨行匹配），漏了就写进 reason 提醒人工复核。
- 整行无命中的行完全不碰，保留原始矢量文字。
- 重排后若超出页宽，回退为「按 span 原位替换」，保证内容不丢。
"""
import pymupdf

from .base import Processor, ProcessError, SkipFile

CJK_FONT = 'china-s'
LATIN_FONT = 'helv'
CENTER_TOL = 20.0     # 行中心与页中心偏差小于该值即视为居中
EDGE_MARGIN = 8.0     # 重排后右边界超出页宽该值则回退
VERIFY_MIN_LEN = 15   # 复查时只看这么长的别名（短的不可能跨行，省时间）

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


def _line_text(line):
    return ''.join(s['text'] for s in line['spans'] if s.get('text'))


def _iter_blocks(page):
    """按阅读顺序产出页面上的文本块。"""
    for block in page.get_text('dict')['blocks']:
        if block.get('type') == 0 and block.get('lines'):
            yield block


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
        leftovers = set()
        for page in doc:
            hits += self._process_page(page, engine)
            leftovers |= self._verify_page(page, engine)
        doc.save(dst, garbage=4, deflate=True)
        return {'status': 'ok', 'hits': hits,
                'reason': self._reason_of(leftovers)}

    @staticmethod
    def _reason_of(leftovers):
        """复查有残留时给出可读警告（其他格式无此问题，仅 PDF 需要）。"""
        if not leftovers:
            return ''
        samples = sorted(leftovers, key=len, reverse=True)[:3]
        shown = '；'.join(a[:16] + '…' for a in samples)
        return (f'警告：{len(leftovers)} 项内容疑似跨行未被替换，'
                f'请人工复核（如 {shown}）')

    def _verify_page(self, page, engine):
        """复查本页是否还有漏掉的长别名。

        用 search_for 反查 —— 它支持跨行匹配，而逐行拼接的文本不行，
        正好用来发现「跨行没替换掉」的漏网之鱼。
        """
        left = set()
        for alias, _ in engine.iter_pairs():
            if len(alias) < VERIFY_MIN_LEN:
                continue
            try:
                if page.search_for(alias):
                    left.add(alias)
            except Exception:
                pass
        return left

    # ---- 单页处理：先规划 → 统一擦除 → 重绘 → 复查 ----
    def _process_page(self, page, engine):
        blocks = list(_iter_blocks(page))
        lines = [ln for b in blocks for ln in b['lines'] if ln.get('spans')]
        if not lines:
            return 0
        # 段落左边界：与它对齐的行一律视为左对齐，避免长行被误判成居中
        left_edge = min(ln['bbox'][0] for ln in lines)

        plans = []
        for block in blocks:
            blk_lines = [ln for ln in block['lines'] if ln.get('spans')]
            plans.extend(self._plan_block(page, blk_lines, engine, left_edge))
        if not plans:
            return 0
        for plan in plans:
            for span in plan['spans']:
                page.add_redact_annot(pymupdf.Rect(span['bbox']))
        page.apply_redactions(images=pymupdf.PDF_REDACT_IMAGE_NONE)
        self._paint(page, plans)
        return sum(plan['hits'] for plan in plans)

    def _plan_block(self, page, blk_lines, engine, left_edge):
        """为一个文本块生成重绘方案，返回 plan 列表（可能为空）。

        先比较「逐行替换」与「整块替换」：结果一致说明没有命中跨越行边界，
        按行处理排版保真度最好；不一致则说明有跨行命中，改用整块重排。
        """
        if not blk_lines:
            return []
        joined = ''.join(_line_text(ln) for ln in blk_lines)
        whole = engine.apply(joined)
        if whole == joined:
            return []                      # 整块无命中，原样保留
        per_line = ''.join(engine.apply(_line_text(ln)) for ln in blk_lines)
        if per_line == whole:
            out = []
            for line in blk_lines:
                plan = self._plan_line(page, line, engine, left_edge)
                if plan:
                    out.append(plan)
            return out
        return [self._plan_whole_block(page, blk_lines, engine)]   # 跨行：整块重排

    def _plan_line(self, page, line, engine, left_edge):
        """为一个有命中的行生成重绘方案；无命中返回 None。"""
        spans = sorted((s for s in line['spans'] if s.get('text')),
                       key=lambda s: s['bbox'][0])
        if not spans:
            return None
        line_text = ''.join(s['text'] for s in spans)
        new_line_text = engine.apply(line_text)
        if new_line_text == line_text:
            return None
        texts = [engine.apply(s['text']) for s in spans]
        if ''.join(texts) != new_line_text:
            # 命中跨越了同行内的多个 span：合并整行文本按首 span 样式重绘，避免漏替换
            first = spans[0]
            width = _text_width(new_line_text, first['size'])
            start = self._start_x(page, line['bbox'], width, left_edge)
            return {
                'spans': spans,
                'items': [{'span': first, 'text': new_line_text, 'gap': 0.0,
                           'width': width}],
                'start_x': start,
                'hits': engine.hit_count(line_text),
                'overflow': start + width > page.rect.width - EDGE_MARGIN,
            }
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
            'hits': engine.hit_count(line_text),
            'overflow': start + width > page.rect.width - EDGE_MARGIN,
        }

    def _plan_whole_block(self, page, blk_lines, engine):
        """跨行命中时的方案：整个块擦掉重排。

        代价是块内排版可能与原文有差异（用 insert_textbox 自动断行），
        但换来的是长内容不会被漏掉 —— 脱敏场景下后者优先。
        """
        spans = [s for ln in blk_lines for s in ln['spans'] if s.get('text')]
        first = spans[0] if spans else blk_lines[0]['spans'][0]
        rect = pymupdf.Rect(
            min(ln['bbox'][0] for ln in blk_lines),
            min(ln['bbox'][1] for ln in blk_lines),
            max(ln['bbox'][2] for ln in blk_lines),
            max(ln['bbox'][3] for ln in blk_lines))
        # 高度给足，避免 insert_textbox 因空间不足截断内容
        rect.y1 = min(rect.y1 + rect.height, page.rect.height)
        text = ''.join(s['text'] for s in spans)
        return {
            'spans': [s for ln in blk_lines for s in ln['spans']],
            'whole': True,
            'text': engine.apply(text),
            'rect': rect,
            'size': max(s['size'] for s in spans),
            'color': pymupdf.sRGB_to_pdf(first.get('color', 0)),
            # 命中数要按拼接后的整块文本算 —— 跨行时各 span 是切开的，
            # 单独算每个都匹配不到，会漏计。
            'hits': engine.hit_count(text),
        }

    @staticmethod
    def _start_x(page, bbox, width, left_edge):
        """居中行保持居中，其余沿用原左边界。"""
        centered = (bbox[0] > left_edge + CENTER_TOL
                    and abs(bbox[0] - (page.rect.width - bbox[2])) < CENTER_TOL)
        if centered:
            return max(0.0, page.rect.width / 2 - width / 2)
        return bbox[0]

    def _paint(self, page, plans):
        """用 TextWriter 绘制全部方案。

        不能用 insert_text：系统里若有同名字体（macOS 的 china-s 会落到
        Heiti），它会改用系统字体绘制，而 Font.text_length 的度量走 MuPDF
        内置字体 —— 两者对 ASCII 的宽度定义差约 40%（全角 vs 半角），
        于是「算出来的落点」和「实际画到哪」对不上，含 ASCII 的代号
        （NK公司、X-金…）会挤到后文。TextWriter 用同一个 Font 对象度量与
        绘制，两者必然一致，字体会嵌进 PDF，跨平台结果也相同。
        """
        writers = {}                       # 颜色 -> TextWriter（同色共用）
        for plan in plans:
            if plan.get('whole'):
                self._paint_whole(page, plan)
            else:
                self._paint_line(page, plan, writers)
        for color, tw in writers.items():
            try:
                tw.write_text(page, color=color)
            except Exception as e:
                raise ProcessError(f'PDF 写入文本失败: {e}')

    def _paint_line(self, page, plan, writers):
        """按方案逐段追加文本；溢出时退回各 span 的原始横向位置。"""
        first = plan['items'][0]['span'] if plan['items'] else None
        if first is None:
            return
        color = pymupdf.sRGB_to_pdf(first.get('color', 0))
        tw = writers.get(color)
        if tw is None:
            tw = writers[color] = pymupdf.TextWriter(page.rect)
        x = plan['start_x']
        for item in plan['items']:
            span = item['span']
            if plan['overflow']:
                self._append(tw, span['bbox'][0], span, item['text'])
            else:
                x += item['gap']
                x += self._append(tw, x, span, item['text'])

    @staticmethod
    def _append(tw, x, span, text):
        """把文本分段追加进 TextWriter，返回实际推进的宽度。"""
        if not text:
            return 0.0
        size = span['size']
        origin = span.get('origin') or (span['bbox'][0], span['bbox'][3])
        end = x
        for name, chunk in _segments(text):
            try:
                tw.append((end, origin[1]), chunk, font=_font(name),
                          fontsize=size)
            except Exception as e:
                raise ProcessError(f'PDF 排版追加失败: {e}')
            end += _font(name).text_length(chunk, size)
        return end - x

    @staticmethod
    def _paint_whole(page, plan):
        """整块重排：交给 insert_textbox 自动断行。

        这条分支只在命中跨越行边界时走（长地址被换行切断）。insert_textbox
        不接受 Font 对象、断行宽度按系统字体算，因此块内排版可能与原文有
        细微差异 —— 但它能自动断行，且处理完还有 search_for 复查兜底，
        宁可排版有差也不能漏替换。
        """
        try:
            rc = page.insert_textbox(
                plan['rect'], plan['text'], fontname=CJK_FONT,
                fontsize=plan['size'], color=plan['color'], align=0)
            if rc < 0:
                # 空间不足时扩充到底部重试一次，避免静默丢字
                expanded = pymupdf.Rect(
                    plan['rect'].x0, plan['rect'].y0,
                    max(plan['rect'].x1, page.rect.width - EDGE_MARGIN),
                    page.rect.height)
                rc = page.insert_textbox(
                    expanded, plan['text'], fontname=CJK_FONT,
                    fontsize=plan['size'], color=plan['color'], align=0)
                if rc < 0:
                    raise ProcessError('文本框空间不足，无法重绘')
        except ProcessError:
            raise
        except Exception as e:
            raise ProcessError(f'PDF 整块重绘失败: {e}')