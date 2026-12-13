from dataclasses import asdict, dataclass
import json
import sys


@dataclass(frozen=True, slots=True)
class PageRankRequest:
    nodes: list[str]
    edges: list[tuple[str, str, float]]
    personalization: list[str]
    alpha: float
    max_iter: int
    tol: float


@dataclass(frozen=True, slots=True)
class RankEntry:
    path: str
    score: float


@dataclass(frozen=True, slots=True)
class PageRankResponse:
    networkx_version: str
    ranks: list[RankEntry]


def decode_request(raw: object) -> PageRankRequest:
    if not isinstance(raw, dict):
        raise ValueError("pagerank request must be a JSON object")
    expected_keys = {"nodes", "edges", "personalization", "alpha", "max_iter", "tol"}
    actual_keys = set(raw.keys())
    if actual_keys != expected_keys:
        raise ValueError(f"unexpected request keys: {sorted(actual_keys)}")
    nodes_raw = raw.get("nodes")
    edges_raw = raw.get("edges")
    pers_raw = raw.get("personalization")
    alpha_raw = raw.get("alpha")
    max_iter_raw = raw.get("max_iter")
    tol_raw = raw.get("tol")
    if not isinstance(nodes_raw, list) or not all(isinstance(n, str) for n in nodes_raw):
        raise ValueError("nodes must be a list of strings")
    if not isinstance(pers_raw, list) or not all(isinstance(n, str) for n in pers_raw):
        raise ValueError("personalization must be a list of strings")
    if not isinstance(edges_raw, list):
        raise ValueError("edges must be a list")
    edges: list[tuple[str, str, float]] = []
    for entry in edges_raw:
        if (
            not isinstance(entry, list)
            or len(entry) != 3
            or not isinstance(entry[0], str)
            or not isinstance(entry[1], str)
            or not isinstance(entry[2], (int, float))
            or isinstance(entry[2], bool)
        ):
            raise ValueError(f"invalid edge entry: {entry!r}")
        edges.append((entry[0], entry[1], float(entry[2])))
    if not isinstance(alpha_raw, (int, float)) or isinstance(alpha_raw, bool):
        raise ValueError("alpha must be a number")
    if not isinstance(max_iter_raw, int) or isinstance(max_iter_raw, bool):
        raise ValueError("max_iter must be an integer")
    if not isinstance(tol_raw, (int, float)) or isinstance(tol_raw, bool):
        raise ValueError("tol must be a number")
    return PageRankRequest(
        nodes=list(nodes_raw),
        edges=edges,
        personalization=list(pers_raw),
        alpha=float(alpha_raw),
        max_iter=max_iter_raw,
        tol=float(tol_raw),
    )


def build_personalization(request: PageRankRequest) -> dict[str, float] | None:
    if not request.personalization:
        return None
    return {node: 1.0 for node in request.personalization}


def main() -> None:
    import networkx

    request = decode_request(json.load(sys.stdin))
    graph = networkx.DiGraph()
    graph.add_nodes_from(request.nodes)
    graph.add_weighted_edges_from(request.edges, weight="weight")
    personalization = build_personalization(request)
    ranks = networkx.pagerank(
        graph,
        alpha=request.alpha,
        personalization=personalization,
        max_iter=request.max_iter,
        tol=request.tol,
        weight="weight",
    )
    response = PageRankResponse(
        networkx_version=networkx.__version__,
        ranks=[RankEntry(path=path, score=score) for path, score in ranks.items()],
    )
    json.dump(asdict(response), sys.stdout)


if __name__ == "__main__":
    main()
