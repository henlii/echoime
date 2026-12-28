#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
"""
EchoIME 路线 A 轻量 GBDT LTR 离线训练脚本（纯 Python + NumPy，零额外依赖）。
使用 ListNet / Softmax 交叉熵一阶与二阶梯度在现有线性+束搜索基础分之上学习非线性残差树，
并在内部留出验证集上择优截断，防止过拟合后导出为 `desktop/third_party/wowtype-core/data/ltr_gbdt.json`。
"""

import argparse
import json
from pathlib import Path
from typing import Dict, List, Tuple

import numpy as np

FEATURE_COUNT = 23


def load_groups(path: Path) -> List[Dict]:
    groups = []
    with path.open("r", encoding="utf-8") as f:
        for line in f:
            line = line.strip()
            if not line:
                continue
            obj = json.loads(line)
            items = obj.get("items", [])
            if len(items) < 2:
                continue
            X = np.array([it["features"] for it in items], dtype=np.float32)
            base = np.array([it["base_score"] for it in items], dtype=np.float64)
            y = np.array([it["label"] for it in items], dtype=np.float64)
            if X.shape[1] != FEATURE_COUNT or y.sum() <= 0:
                continue
            if not (np.all(np.isfinite(X)) and np.all(np.isfinite(base))):
                continue
            groups.append({"cat": obj.get("cat", ""), "X": X, "base": base, "y": y})
    return groups


def softmax_group(scores: np.ndarray) -> np.ndarray:
    shifted = scores - np.max(scores)
    exps = np.exp(np.clip(shifted, -40.0, 40.0))
    s = np.sum(exps)
    if s <= 0.0:
        return np.full_like(scores, 1.0 / len(scores))
    return exps / s


def eval_metrics(groups: List[Dict], preds: List[np.ndarray]) -> Tuple[float, float, float]:
    top1 = 0
    mrr = 0.0
    loss = 0.0
    for g, p in zip(groups, preds):
        scores = g["base"] + p
        probs = softmax_group(scores)
        pos = int(np.argmax(g["y"]))
        loss -= float(np.log(max(probs[pos], 1e-12)))
        order = np.argsort(-scores, kind="stable")
        rank = int(np.where(order == pos)[0][0]) + 1
        if rank == 1:
            top1 += 1
        mrr += 1.0 / rank
    n = max(len(groups), 1)
    return top1 / n, mrr / n, loss / n


def fit_tree(
    X: np.ndarray,
    grad: np.ndarray,
    hess: np.ndarray,
    max_depth: int,
    reg_lambda: float,
    min_child_weight: float,
    min_gain: float,
    max_leaf_val: float,
) -> List[List[float]]:
    """拟合一棵扁平数组结构的回归树：每个节点为 [feat_idx, thresh, left, right, leaf_val]。"""
    nodes: List[List[float]] = []

    def build(indices: np.ndarray, depth: int) -> int:
        node_idx = len(nodes)
        G = float(np.sum(grad[indices]))
        H = float(np.sum(hess[indices]))
        leaf_val = float(np.clip(-G / (H + reg_lambda), -max_leaf_val, max_leaf_val))
        nodes.append([0, 0.0, 0, 0, round(leaf_val, 5)])

        if depth >= max_depth or len(indices) < 6 or H < 2.0 * min_child_weight:
            return node_idx

        parent_score = (G * G) / (H + reg_lambda)
        best_gain = min_gain
        best_feat = -1
        best_thresh = 0.0
        best_left_mask = None

        sub_X = X[indices]
        sub_g = grad[indices]
        sub_h = hess[indices]

        for f in range(FEATURE_COUNT):
            # 跳过 ltr_valid（索引 13），避免训练（0）与推理（1）常量偏移
            if f == 13:
                continue
            col = sub_X[:, f]
            uniq = np.unique(col)
            if len(uniq) <= 1:
                continue
            # 最多取 24 个分位候选阈值，先取整至导出精度再切分，确保训练/推理分流完全一致
            if len(uniq) > 25:
                qs = np.linspace(0.04, 0.96, 24)
                cands = np.unique(np.round(np.quantile(col, qs), 5))
            else:
                cands = np.unique(np.round(0.5 * (uniq[:-1] + uniq[1:]), 5))
            for th in cands:
                left_mask = col <= th
                h_l = float(np.sum(sub_h[left_mask]))
                h_r = H - h_l
                if h_l < min_child_weight or h_r < min_child_weight:
                    continue
                g_l = float(np.sum(sub_g[left_mask]))
                g_r = G - g_l
                gain = 0.5 * (
                    (g_l * g_l) / (h_l + reg_lambda)
                    + (g_r * g_r) / (h_r + reg_lambda)
                    - parent_score
                )
                if gain > best_gain:
                    best_gain = gain
                    best_feat = f
                    best_thresh = float(th)
                    best_left_mask = left_mask

        if best_feat < 0 or best_left_mask is None:
            return node_idx

        left_idx = build(indices[best_left_mask], depth + 1)
        right_idx = build(indices[~best_left_mask], depth + 1)
        nodes[node_idx] = [
            int(best_feat),
            round(best_thresh, 5),
            int(left_idx),
            int(right_idx),
            0.0,
        ]
        return node_idx

    build(np.arange(len(X)), 0)
    return nodes


def predict_tree(nodes: List[List[float]], X: np.ndarray) -> np.ndarray:
    out = np.empty(len(X), dtype=np.float64)
    for row_i in range(len(X)):
        idx = 0
        row = X[row_i]
        while True:
            n = nodes[idx]
            if n[2] == 0 and n[3] == 0:
                out[row_i] = n[4]
                break
            idx = int(n[2]) if row[int(n[0])] <= n[1] else int(n[3])
    return out


def main():
    parser = argparse.ArgumentParser(description="训练 EchoIME 轻量 GBDT LTR 模型")
    parser.add_argument("train_jsonl", type=Path)
    parser.add_argument(
        "--output",
        type=Path,
        default=Path("desktop/third_party/wowtype-core/data/ltr_gbdt.json"),
    )
    parser.add_argument("--trees", type=int, default=32)
    parser.add_argument("--depth", type=int, default=3)
    parser.add_argument("--lr", type=float, default=0.08)
    parser.add_argument("--reg-lambda", type=float, default=6.0)
    parser.add_argument("--min-child-weight", type=float, default=4.0)
    parser.add_argument("--min-gain", type=float, default=0.05)
    parser.add_argument("--seed", type=int, default=42)
    args = parser.parse_args()

    groups = load_groups(args.train_jsonl)
    if len(groups) < 20:
        raise SystemExit(f"训练组数量过少: {len(groups)}")

    rng = np.random.default_rng(args.seed)
    order = rng.permutation(len(groups))
    val_n = max(1, int(len(groups) * 0.18))
    val_groups = [groups[i] for i in order[:val_n]]
    train_groups = [groups[i] for i in order[val_n:]]

    train_preds = [np.zeros(len(g["y"]), dtype=np.float64) for g in train_groups]
    val_preds = [np.zeros(len(g["y"]), dtype=np.float64) for g in val_groups]

    tr_t1, tr_mrr, tr_loss = eval_metrics(train_groups, train_preds)
    va_t1, va_mrr, va_loss = eval_metrics(val_groups, val_preds)
    print(
        f"[iter 00] train: top1={tr_t1*100:.2f}% mrr={tr_mrr:.4f} loss={tr_loss:.4f} | "
        f"val: top1={va_t1*100:.2f}% mrr={va_mrr:.4f} loss={va_loss:.4f}"
    )

    X_train_all = np.vstack([g["X"] for g in train_groups])
    trees: List[List[List[float]]] = []
    best_val_loss = va_loss
    best_val_t1 = va_t1
    best_tree_count = 0

    for t in range(1, args.trees + 1):
        grads = []
        hesses = []
        for g, p in zip(train_groups, train_preds):
            probs = softmax_group(g["base"] + p)
            grads.append(probs - g["y"])
            hesses.append(np.maximum(probs * (1.0 - probs), 1e-4))
        grad_all = np.concatenate(grads)
        hess_all = np.concatenate(hesses)

        tree = fit_tree(
            X_train_all,
            grad_all,
            hess_all,
            max_depth=args.depth,
            reg_lambda=args.reg_lambda,
            min_child_weight=args.min_child_weight,
            min_gain=args.min_gain,
            max_leaf_val=0.8,
        )
        # 缩放叶子权重直接乘进树叶，推理时 scale=1.0 即可
        for node in tree:
            if node[2] == 0 and node[3] == 0:
                node[4] = round(node[4] * args.lr, 5)
        trees.append(tree)

        for g, p in zip(train_groups, train_preds):
            p += predict_tree(tree, g["X"])
        for g, p in zip(val_groups, val_preds):
            p += predict_tree(tree, g["X"])

        tr_t1, tr_mrr, tr_loss = eval_metrics(train_groups, train_preds)
        va_t1, va_mrr, va_loss = eval_metrics(val_groups, val_preds)
        if t % 4 == 0 or t == args.trees:
            print(
                f"[iter {t:02d}] train: top1={tr_t1*100:.2f}% mrr={tr_mrr:.4f} loss={tr_loss:.4f} | "
                f"val: top1={va_t1*100:.2f}% mrr={va_mrr:.4f} loss={va_loss:.4f}"
            )
        if va_loss < best_val_loss - 1e-4 and va_t1 >= best_val_t1 - 1e-6:
            best_val_loss = va_loss
            best_val_t1 = va_t1
            best_tree_count = t

    kept_trees = trees[:best_tree_count]
    payload = {
        "version": 1,
        "base_score": 0.0,
        "scale": 1.0,
        "trees": kept_trees,
    }
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(
        json.dumps(payload, separators=(",", ":")), encoding="utf-8"
    )
    print(
        f"已导出 {len(kept_trees)} 棵树 (val top1={best_val_t1*100:.2f}%, loss={best_val_loss:.4f}) "
        f"-> {args.output} ({args.output.stat().st_size} bytes)"
    )


if __name__ == "__main__":
    main()
