using Pkg.Artifacts

# Stage a Julia artifact tree from exact flat inputs and print its tree hash.
# Usage: make_artifact.jl STAGE_DIR
# STAGE_DIR must contain libfhcore.so, fhcore.h and PROVENANCE.toml.
stage = ARGS[1]
isdir(stage) || error("missing stage dir")
for name in ("libfhcore.so", "fhcore.h", "PROVENANCE.toml")
    isfile(joinpath(stage, name)) || error("missing staged file: $name")
end
hash = create_artifact() do artifact_dir
    for name in ("libfhcore.so", "fhcore.h", "PROVENANCE.toml")
        cp(joinpath(stage, name), joinpath(artifact_dir, name))
    end
end
println("tree_hash=", hash)
println("artifact_dir=", artifact_path(hash))
