#version 450
// Спокойный перелив без мерцания.
layout(location = 0) flat in vec4 color;
layout(location = 0) out vec4 result;
void main() {
    vec2 at = gl_FragCoord.xy / 1080.0;
    float t = color.x, wave = sin(at.x * 3.0 + t) + sin(at.y * 2.5 - t * 0.7) + sin((at.x + at.y) * 2.0 + t * 0.4);
    result = vec4(mix(vec3(0.05, 0.08, 0.2), vec3(0.25, 0.65, 0.75), wave / 6.0 + 0.5), 1.0);
}
