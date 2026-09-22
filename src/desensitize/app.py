"""Tkinter 图形界面：映射录入/编辑/保存、输入输出选择、批量脱敏、日志展示与导出。

映射表为行结构（序号/公司名称/公司简称/代号/备注 5 列），全部可在界面内
双击编辑、增删、另存为 JSON，并记忆上次配置路径。全程离线无联网。
工作线程跑批量，通过 root.after 回主线程刷新 UI，避免界面卡死。
"""
import json
import os
import sys
import threading
import tkinter as tk
from tkinter import filedialog, messagebox, ttk

from .batch import process_batch
from .engine import Engine
from .mapping import GUI_COLUMNS, load_rows, rows_to_engine_rules


def _base_dir():
    return getattr(sys, '_MEIPASS', os.path.abspath(
        os.path.join(os.path.dirname(__file__), '..', '..')))


def _default_rules_path():
    return os.path.join(_base_dir(), 'config', 'rules.json')


def _last_config_path():
    d = os.path.expanduser('~/.desensitize')
    os.makedirs(d, exist_ok=True)
    return os.path.join(d, 'last.json')


def _load_last_rules_path():
    try:
        with open(_last_config_path(), encoding='utf-8') as f:
            return json.load(f).get('rules_path')
    except Exception:
        return None


def _save_last_rules_path(path):
    try:
        with open(_last_config_path(), 'w', encoding='utf-8') as f:
            json.dump({'rules_path': path}, f)
    except Exception:
        pass


class App:
    def __init__(self, root):
        self.root = root
        root.title('离线批量脱敏工具')
        root.geometry('1000x740')
        self.rules_path = tk.StringVar(
            value=_load_last_rules_path() or _default_rules_path())
        self.input_path = tk.StringVar()
        self.output_dir = tk.StringVar()
        self.is_folder = tk.BooleanVar(value=False)
        self.rows = []          # [{seq,full,short,code,note}, ...] 可编辑数据源
        self.engine = None
        self.logger = None
        self._build_ui()
        self._load_rules()

    def _build_ui(self):
        pad = {'padx': 6, 'pady': 4}
        # ① 映射区（5 列，可录入/编辑/保存）
        fm = ttk.LabelFrame(self.root, text='① 映射配置（双击编辑、可增删/另存）')
        fm.pack(fill='x', **pad)
        top = ttk.Frame(fm)
        top.pack(fill='x', padx=6, pady=4)
        ttk.Entry(top, textvariable=self.rules_path).pack(
            side='left', fill='x', expand=True, padx=(0, 4))
        ttk.Button(top, text='选择', command=self._choose_rules).pack(side='left', padx=2)
        ttk.Button(top, text='加载', command=self._load_rules).pack(side='left', padx=2)
        ttk.Button(top, text='保存配置', command=self._save_rules).pack(side='left', padx=2)
        keys = [c[0] for c in GUI_COLUMNS]
        self.map_preview = ttk.Treeview(fm, columns=keys, show='headings', height=10)
        for k, t, w in GUI_COLUMNS:
            self.map_preview.heading(k, text=t)
            self.map_preview.column(k, width=w, anchor='w')
        self.map_preview.bind('<Double-1>', self._edit_cell)
        self.map_preview.pack(fill='x', padx=6, pady=2)
        btns = ttk.Frame(fm)
        btns.pack(fill='x', padx=6, pady=4)
        ttk.Button(btns, text='新增行', command=self._add_row).pack(side='left', padx=2)
        ttk.Button(btns, text='删除选中行', command=self._del_row).pack(side='left', padx=2)
        ttk.Label(btns, text='（双击行可编辑；公司名称+公司简称均作为匹配源）').pack(
            side='left', padx=8)
        # ② 输入
        fi = ttk.LabelFrame(self.root, text='② 待处理（文件或文件夹）')
        fi.pack(fill='x', **pad)
        ttk.Radiobutton(fi, text='单文件', variable=self.is_folder,
                        value=False).pack(side='left', padx=6)
        ttk.Radiobutton(fi, text='文件夹', variable=self.is_folder,
                        value=True).pack(side='left')
        ttk.Entry(fi, textvariable=self.input_path).pack(
            side='left', fill='x', expand=True, padx=6)
        ttk.Button(fi, text='选择', command=self._choose_input).pack(side='left', padx=2)
        # ③ 输出
        fo = ttk.LabelFrame(self.root, text='③ 输出目录')
        fo.pack(fill='x', **pad)
        ttk.Entry(fo, textvariable=self.output_dir).pack(
            side='left', fill='x', expand=True, padx=6)
        ttk.Button(fo, text='选择', command=self._choose_output).pack(side='left', padx=2)
        # ④ 操作
        fr = ttk.Frame(self.root)
        fr.pack(fill='x', **pad)
        self.btn_run = ttk.Button(fr, text='开始脱敏', command=self._start)
        self.btn_run.pack(side='left', padx=6)
        self.progress = ttk.Progressbar(fr, mode='determinate')
        self.progress.pack(side='left', fill='x', expand=True, padx=6)
        self.lbl_progress = ttk.Label(fr, text='')
        self.lbl_progress.pack(side='left', padx=6)
        # ⑤ 日志
        fl = ttk.LabelFrame(self.root, text='④ 处理日志')
        fl.pack(fill='both', expand=True, **pad)
        cols = (('time', '时间', 120), ('path', '路径', 320),
                ('status', '状态', 70), ('hits', '命中', 50),
                ('reason', '原因', 220))
        self.log_tree = ttk.Treeview(fl, columns=[c[0] for c in cols],
                                    show='headings', height=12)
        for k, t, w in cols:
            self.log_tree.heading(k, text=t)
            self.log_tree.column(k, width=w, anchor='w')
        self.log_tree.pack(fill='both', expand=True, padx=6, pady=4)
        ttk.Button(fl, text='导出日志CSV', command=self._export_log).pack(
            anchor='e', padx=6, pady=4)

    # ---- 映射录入/编辑/保存 ----
    def _choose_rules(self):
        p = filedialog.askopenfilename(filetypes=[('JSON', '*.json')])
        if p:
            self.rules_path.set(p)
            self._load_rules()

    def _load_rules(self):
        try:
            self.rows = load_rows(self.rules_path.get())
        except Exception as e:
            messagebox.showerror('映射加载失败', str(e))
            return
        self._refresh_tree()
        self._rebuild_engine()
        _save_last_rules_path(self.rules_path.get())

    def _refresh_tree(self):
        self.map_preview.delete(*self.map_preview.get_children())
        keys = [c[0] for c in GUI_COLUMNS]
        for r in self.rows:
            self.map_preview.insert('', 'end',
                                     values=[r.get(k, '') for k in keys])

    def _rebuild_engine(self):
        self.engine = Engine(rows_to_engine_rules(self.rows))

    def _edit_dialog(self, title, row=None):
        """弹 5 字段表单（均非必填），返回 dict 或 None。"""
        row = row or {}
        dlg = tk.Toplevel(self.root)
        dlg.title(title)
        dlg.transient(self.root)
        dlg.grab_set()
        vals = {k: tk.StringVar(value=row.get(k, '')) for k, _, _ in GUI_COLUMNS}
        for i, (k, label, _) in enumerate(GUI_COLUMNS):
            ttk.Label(dlg, text=label).grid(row=i, column=0, padx=6, pady=5, sticky='e')
            ttk.Entry(dlg, textvariable=vals[k], width=48).grid(
                row=i, column=1, padx=6, pady=5)
        result = {}

        def ok():
            for k in vals:
                result[k] = vals[k].get().strip()
            if not any(result.values()):
                messagebox.showinfo('提示', '至少填写一个字段', parent=dlg)
                return
            dlg.destroy()

        def cancel():
            dlg.destroy()
        ttk.Button(dlg, text='确定', command=ok).grid(
            row=len(GUI_COLUMNS), column=0, padx=6, pady=8)
        ttk.Button(dlg, text='取消', command=cancel).grid(
            row=len(GUI_COLUMNS), column=1, padx=6, pady=8)
        self.root.wait_window(dlg)
        return result or None

    def _add_row(self):
        result = self._edit_dialog('新增映射行')
        if result:
            self.rows.append(result)
            self._refresh_tree()
            self._rebuild_engine()
            self.map_preview.see(self.map_preview.get_children()[-1])

    def _edit_cell(self, _event):
        item = self.map_preview.focus()
        if not item:
            return
        idx = self.map_preview.index(item)
        result = self._edit_dialog('编辑映射行', self.rows[idx])
        if result:
            self.rows[idx].update(result)
            self._refresh_tree()
            self._rebuild_engine()

    def _del_row(self):
        item = self.map_preview.focus()
        if not item:
            messagebox.showinfo('提示', '请先选中要删除的行')
            return
        del self.rows[self.map_preview.index(item)]
        self._refresh_tree()
        self._rebuild_engine()

    def _save_rules(self):
        p = filedialog.asksaveasfilename(
            defaultextension='.json', filetypes=[('JSON', '*.json')])
        if not p:
            return
        payload = {
            'version': 2,
            'columns': [c[1] for c in GUI_COLUMNS],
            'match_mode': 'substring_case_insensitive',
            'ordering': 'alias_length_desc',
            'rows': self.rows,
            'rules': rows_to_engine_rules(self.rows),
        }
        try:
            with open(p, 'w', encoding='utf-8') as f:
                json.dump(payload, f, ensure_ascii=False, indent=2)
        except Exception as e:
            messagebox.showerror('保存失败', str(e))
            return
        self.rules_path.set(p)
        _save_last_rules_path(p)
        messagebox.showinfo('已保存', f'映射配置已保存到:\n{p}')

    # ---- 输入/输出 ----
    def _choose_input(self):
        if self.is_folder.get():
            p = filedialog.askdirectory()
        else:
            p = filedialog.askopenfilename(filetypes=[
                ('文档', '*.docx *.xlsx *.pdf *.txt')])
        if p:
            self.input_path.set(p)

    def _choose_output(self):
        p = filedialog.askdirectory()
        if p:
            self.output_dir.set(p)

    # ---- 批量脱敏 ----
    def _start(self):
        if not self.engine or not self.engine._pairs:
            messagebox.showwarning('提示', '请先加载或录入映射配置')
            return
        if not self.input_path.get() or not self.output_dir.get():
            messagebox.showwarning('提示', '请选择输入与输出目录')
            return
        self.btn_run.config(state='disabled')
        self.log_tree.delete(*self.log_tree.get_children())
        self.progress['value'] = 0
        self.lbl_progress.config(text='处理中...')
        threading.Thread(target=self._run, daemon=True).start()

    def _run(self):
        from .logger import Logger
        self.logger = Logger()

        def cb(done, total, f):
            self.root.after(0, self._update_progress, done, total, f)
        try:
            process_batch(self.input_path.get(), self.output_dir.get(),
                           self.engine, self.logger, progress_cb=cb)
            self.root.after(0, self._finish)
        except Exception as e:
            self.root.after(0, self._fail, str(e))

    def _update_progress(self, done, total, f):
        pct = done * 100 // total if total else 0
        self.progress['value'] = pct
        self.lbl_progress.config(text=f'{done}/{total}')
        if self.logger and self.logger.records:
            r = self.logger.records[-1]
            self.log_tree.insert('', 'end', values=(
                r['time'], r['path'], r['status'], r['hits'], r['reason']))
            kids = self.log_tree.get_children()
            if kids:
                self.log_tree.see(kids[-1])

    def _finish(self):
        self.btn_run.config(state='normal')
        self.lbl_progress.config(text=f'完成: {self.logger.summary()}')
        messagebox.showinfo('完成', f'处理完成\n{self.logger.summary()}')

    def _fail(self, msg):
        self.btn_run.config(state='normal')
        self.lbl_progress.config(text='失败')
        messagebox.showerror('处理失败', msg)

    def _export_log(self):
        if not self.logger or not self.logger.records:
            messagebox.showinfo('提示', '暂无日志')
            return
        p = filedialog.asksaveasfilename(defaultextension='.csv',
                                         filetypes=[('CSV', '*.csv')])
        if p:
            self.logger.export(p)
            messagebox.showinfo('已导出', p)


def main():
    root = tk.Tk()
    App(root)
    root.mainloop()
