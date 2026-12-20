// The initial network field already contains the entire connected volume.
// All consumers sample its growing ellipsoid in normalized Source coordinates.
fn smoke_reveal(uvw: vec3<f32>, edges: vec2<f32>) -> f32 {
    if (edges.x == edges.y) {
        return edges.x;
    }
    let q = (uvw - vec3<f32>(0.5)) * vec3<f32>(1.0, 1.0, 1.2);
    return 1.0 - smoothstep(edges.x, edges.y, length(q));
}
