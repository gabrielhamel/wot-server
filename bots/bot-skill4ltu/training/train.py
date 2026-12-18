"""Train on complete battles and report held-out driving metrics."""

import argparse
import json
from pathlib import Path

import numpy as np
import onnx
import pyarrow.parquet as pq
import torch
from torch import nn
from torch.nn import functional as F


class Driver(nn.Module):
    def __init__(self):
        super().__init__()
        self.encoder = nn.Sequential(nn.Linear(9, 24), nn.ReLU())
        self.memory = nn.GRU(24, 24, batch_first=True)
        self.head = nn.Linear(24, 8)

    def forward(self, history):
        states, _ = self.memory(self.encoder(history))
        scores = self.head(states[:, -1])
        drift = history[:, -1, :2] * 2
        return torch.cat((scores[:, :6], scores[:, 6:] + drift), dim=1)


def train(dataset, output, epochs):
    torch.manual_seed(42)
    torch.set_num_threads(1)
    table = pq.read_table(dataset)
    battles = np.array(table["battle"].to_pylist())
    unique = np.unique(battles)
    if len(unique) < 5:
        raise ValueError("Need at least five distinct battles")
    validation = torch.from_numpy(np.isin(battles, unique[::5]))
    train_ids = torch.where(~validation)[0]
    x = torch.tensor(table["history"].to_pylist(), dtype=torch.float32)
    y = torch.tensor([table[k].to_pylist() for k in ("throttle", "steering")]).T
    target = torch.tensor([table[k].to_pylist() for k in ("forward", "right")]).T
    print(
        f"{len(unique)} battles, {len(train_ids)} train, {validation.sum()} validation"
    )
    model = Driver()
    optimizer = torch.optim.Adam(model.parameters(), lr=0.004)
    # A handful of starts per battle would otherwise be dominated by parked tanks.
    openings = train_ids[x[train_ids, -1, 8] > 0.5]
    samples = torch.cat((train_ids, openings.repeat(24)))
    for _ in range(epochs):
        for ids in samples[torch.randperm(len(samples))].split(512):
            pred = model(x[ids])
            loss = (
                F.cross_entropy(pred[:, :3], y[ids, 0])
                + F.cross_entropy(pred[:, 3:6], y[ids, 1])
                + F.smooth_l1_loss(pred[:, 6:], target[ids] / 30, beta=0.1)
            )
            optimizer.zero_grad()
            loss.backward()
            optimizer.step()

    model.eval()
    with torch.no_grad():
        pred = model(x[validation])
        times = torch.tensor(table["millis"].to_pylist())[validation]
        files = battles[validation.numpy()]
        adjacent = (times[1:] - times[:-1] == 200) & torch.from_numpy(
            files[1:] == files[:-1]
        )
        for i, name in enumerate(("throttle", "steering")):
            choice = pred[:, i * 3 : i * 3 + 3].argmax(1)
            truth = y[validation, i]
            majority = y[train_ids, i].mode().values
            previous = truth[:-1][adjacent]
            current = truth[1:][adjacent]
            changed = previous != current
            correct = choice[1:][adjacent] == current
            print(
                name,
                "accuracy",
                (choice == truth).float().mean().item(),
                "constant baseline",
                (truth == majority).float().mean().item(),
            )
            if changed.any():
                print(
                    name,
                    "transitions",
                    int(changed.sum()),
                    "accuracy on transitions",
                    correct[changed].float().mean().item(),
                    "repeat previous label on adjacent samples",
                    (~changed).float().mean().item(),
                )
        for name, estimate in (
            ("predicted", pred[:, 6:] * 30),
            ("constant velocity", x[validation, -1, :2] * 60),
            ("stationary", 0),
        ):
            error = (target[validation] - estimate).norm(dim=1)
            print(name, "3s mean error (m)", error.mean().item())

    torch.onnx.export(
        model,
        x[:1],
        output,
        input_names=["history"],
        output_names=["drive"],
        opset_version=17,
        dynamo=False,
    )
    onnx.checker.check_model(str(output))
    output.with_suffix(".json").write_text(
        json.dumps(
            [
                [window.tolist(), prediction.tolist()]
                for window, prediction in zip(x[validation][::500], pred[::500])
            ]
        )
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("dataset", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--epochs", type=int, default=12)
    args = parser.parse_args()
    if args.epochs < 1:
        parser.error("epochs must be positive")
    train(args.dataset, args.output, args.epochs)
