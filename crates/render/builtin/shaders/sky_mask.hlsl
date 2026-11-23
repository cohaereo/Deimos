#include "include/screen_space_vs.hlsl"

Texture2D depth : register(t0);
SamplerState samplerState : register(s0);

float4 mainPS(VSOutput input) : SV_TARGET {
  float t = depth.Sample(samplerState, input.uv).r;

  if (t == 0.0f) {
    return float4(1.0, 1.0, 1.0, 1.0);
  } else {
    return float4(0.0, 0.0, 0.0, 1.0);
  }
}
