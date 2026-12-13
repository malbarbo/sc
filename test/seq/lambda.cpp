#include <algorithm>
#include <cstdio>
#include <vector>
//%%
std::vector<int> v{3, 1, 2};
//%%
std::sort(v.begin(), v.end(), [](int a, int b) { return a > b; });
//%%
auto twice = [](auto x) { return 2 * x; };
//%%
for (int x : v) std::printf("%d\n", twice(x));
//%%
int total = 0;
//%%
std::for_each(v.begin(), v.end(), [](int x) { total += x; });
//%%
int main() { std::printf("%d\n", total); }
