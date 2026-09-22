"""处理日志：记录每文件状态，支持 CSV 导出与汇总。"""
import csv
from collections import Counter
from datetime import datetime


class Logger:
    def __init__(self):
        self.records = []

    def log(self, path, status, hits=0, reason=''):
        self.records.append({
            'time': datetime.now().strftime('%Y-%m-%d %H:%M:%S'),
            'path': path, 'status': status, 'hits': hits, 'reason': reason,
        })

    def export(self, csv_path):
        with open(csv_path, 'w', newline='', encoding='utf-8-sig') as f:
            w = csv.DictWriter(f, fieldnames=['time', 'path', 'status', 'hits', 'reason'])
            w.writeheader()
            w.writerows(self.records)

    def summary(self):
        c = Counter(r['status'] for r in self.records)
        return dict(c)
