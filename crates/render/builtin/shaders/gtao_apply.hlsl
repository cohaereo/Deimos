#include "include/screen_space_vs.hlsl"

Texture2D<float4> scene_color : register(t0);
Texture2D<float2> occlusion : register(t1);

float4 mainPS(VSOutput input) : SV_Target {
  int2 pixel = int2(input.pos.xy);
  float ao = saturate(occlusion.Load(int3(pixel, 0)).x);

  float4 color = scene_color.Load(int3(pixel, 0));
  return float4(color.xyz * ao, color.w);
}
