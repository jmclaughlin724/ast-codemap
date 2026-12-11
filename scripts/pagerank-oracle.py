import json
import sys

import networkx


def main() -> None:
    request = json.load(sys.stdin)
    graph = networkx.DiGraph()
    graph.add_nodes_from(request["nodes"])
    graph.add_weighted_edges_from(request["edges"], weight="weight")
    personalization = {node: 1.0 for node in request["personalization"]}
    ranks = networkx.pagerank(
        graph,
        alpha=request["alpha"],
        personalization=personalization,
        max_iter=request["max_iter"],
        tol=request["tol"],
        weight="weight",
    )
    json.dump(
        {
            "networkx_version": networkx.__version__,
            "ranks": [{"path": path, "score": score} for path, score in ranks.items()],
        },
        sys.stdout,
    )


main()
